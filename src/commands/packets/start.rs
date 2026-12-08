//! Provides `super-code packets start`, which starts one orchestrator for each
//! packet made ready as a detached run, to support orchestrators that work in parallel
//! so that each gets exactly the job, prompt and validation the screen showed.

use std::fs::{self, File};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;

use super::super::orchestration::{checked_table, role_lines, stale};
use super::super::run::ORCHESTRATION;
use super::super::stdout::print_to_stdout;
use super::screen::job_hash;
use super::{JobPlace, job_error, packets_of};
use crate::config::orchestration::Confirm;
use crate::error::Error;
use crate::halt;
use crate::packets::{BRIEF_FILE, FITTED_FILE, VALIDATION_FILE, file_hash, git};
use crate::store::{JobField, PacketField, PacketRecord, Store};

/// The prompt each orchestrator is started with, kept in its packet.
pub(super) const PROMPT_FILE: &str = "prompt.md";
/// The branch checked out when the job started, kept in the job folder.
pub(super) const START_BRANCH_FILE: &str = "start-branch.txt";
/// What the detached run prints, kept in its packet.
const LOG_FILE: &str = "run.jsonl";
const ERROR_FILE: &str = "run.stderr";
/// How long a detached run may take to record itself.
const START_LIMIT: Duration = Duration::from_secs(120);

/// The owner's decision to confirm: the judge is never the author of what it
/// judges. Make this empty to let an orchestrator do small jobs itself.
const NO_WRITING: &str =
    " You do not write the work yourself; a small fix also goes to a worker, by resuming its run.";

/// The fixed text every orchestrator gets after its fitted job (design 9.2).
fn fixed_text(packet: &PacketRecord, brief: &Path, tree: &Path) -> String {
    let tree_text = tree.display().to_string();
    let roles = packet
        .decision
        .as_ref()
        .map(|decision| role_lines(decision, &tree_text))
        .unwrap_or_default()
        .join("\n");
    format!(
        "\
## How this job runs

You are the orchestrator of this job. Workers do the work. You start them, read their work, and judge it against the validation file.{NO_WRITING}

Files:
- Validation: {packet}/{VALIDATION_FILE}. Do not change it.
- The whole request, for context only: {brief}.
- Your worktree: {tree_text}. All work happens in it.

{roles}

Rules:
- [ ] Start every agent with `super-code run`, with a purpose from `super-code config list`. Do not use the sub-agent tool of your own harness.
- [ ] Give each parallel writer its own worktree: `super-code tree new`, then `super-code tree merge <path>`.
- [ ] Read the diff of each worker, not only its summary.

Loop:
1. Start the worker.
2. When it ends, run `super-code check run`. Super-code runs every check that has a command.
3. For each check without a command, read the work. IF it passes, THEN run `super-code check pass <ID> --evidence \"<path:line, or command and output>\"`.
4. IF a must fails, THEN give the failure to the worker: `super-code run --resume <run> \"<failure>\"`. Go to step 2.
5. IF a negotiable cannot pass, THEN run `super-code check fail <ID> --reason \"<why>\"`. Continue.
6. Run `super-code check done`. IF it lists open checks, THEN go to step 2.
Do this loop UNTIL `super-code check done` accepts the job, OR a must is blocked.

Stops:
- IF you know that a must cannot pass, THEN run `super-code check block <ID> --reason \"<why>\"`, and stop. This stops the whole request.
- IF super-code tells you to step up, THEN start the next attempt with the step-up purpose.
- IF super-code says that a must is blocked, THEN stop.
- IF super-code prints a line that starts with `super-code HALT:`, THEN stop at once, and end with that line.

Each `check` command prints a meter: the time, runs, tokens and cost of this job so far.

When `super-code check done` accepts the job, end with a short report: the pattern and workers you used and why, what changed, and the reason for each negotiable that was not met.
",
        packet = packet.dir,
        brief = brief.display(),
    )
}

/// The checks before anything starts: no halt, a job made ready (and
/// confirmed, where the table asks the person) whose files, decisions and
/// models still match, every validation file as recorded, and a git repository.
fn refuse_unless_startable(
    place: &JobPlace,
    store: &Store,
    packets: &[PacketRecord],
    config: &str,
) -> Result<(), Error> {
    halt::refuse_if_open(store)?;
    let asked = checked_table(&place.project, store)?.confirm == Confirm::Person;
    let again = match asked {
        true => format!(
            "run `super-code packets ready {}`, show the person the new screen and confirm again",
            place.job
        ),
        false => format!("run `super-code packets ready {}` again", place.job),
    };
    let job = store.job(&place.job)?;
    let confirmed = job.as_ref().and_then(|job| job.confirmed_hash.clone());
    let Some(confirmed) = confirmed else {
        let problem = match asked {
            true => "it is not confirmed; the person confirms it first".to_owned(),
            false => format!(
                "it is not ready; run `super-code packets ready {}` first",
                place.job
            ),
        };
        return Err(job_error(&place.job, &problem));
    };
    if job.is_some_and(|job| job.status != "confirmed") {
        return Err(job_error(&place.job, "it has started already"));
    }
    for packet in packets {
        let validation = Path::new(&packet.dir).join(VALIDATION_FILE);
        if !validation.is_file() || !Path::new(&packet.dir).join(FITTED_FILE).is_file() {
            let message = format!("packet {} lacks a file it was made ready with", packet.dir);
            return Err(halt::raise(store, "packet-missing", &message));
        }
        if packet.validation_hash.as_deref() != Some(file_hash(&validation).as_str()) {
            let message = format!(
                "{} changed after `packets ready` showed it",
                validation.display()
            );
            return Err(halt::raise(store, "validation-changed", &message));
        }
    }
    if job_hash(packets) != confirmed {
        return Err(job_error(
            &place.job,
            &format!("its files changed since `packets ready` showed them; {again}"),
        ));
    }
    let stale = stale(&place.project, config, packets)?;
    if !stale.is_empty() {
        return Err(job_error(
            &place.job,
            &format!(
                "the job, checks, table or models of {} changed since `packets ready` showed \
                 them, or it named another config; {again}",
                stale.join(", ")
            ),
        ));
    }
    if !git::is_repository(&place.project) {
        let message = format!("{} is not a git repository", place.project.display());
        return Err(job_error(
            &place.job,
            &format!(
                "{message}; a job needs git for its worktrees and its commit, so run `git init` first"
            ),
        ));
    }
    Ok(())
}

/// # Errors
/// The refusals and halts of [`refuse_unless_startable`], and the errors of
/// starting the runs.
pub(super) fn start(place: &JobPlace, store: &Store, config: &str) -> Result<(), Error> {
    let packets = packets_of(place, store)?;
    refuse_unless_startable(place, store, &packets, config)?;
    // Its .gitignore keeps the job folders and the store out of the base.
    let folder = place.project.join(crate::config::FOLDER);
    crate::config::ensure_folder(&folder).map_err(|source| Error::Io {
        path: folder,
        source,
    })?;
    let worktree_failed =
        |error: git::GitError| halt::raise(store, "worktree-failed", &error.to_string());
    let top = git::top(&place.project).map_err(worktree_failed)?;
    // An earlier start that failed half way made the base already; the
    // orchestrators it did start work from it, so the others must too.
    let earlier = store.job(&place.job)?.and_then(|job| job.base);
    let base = match earlier {
        Some(base) => base,
        None => {
            let message = format!("super-code: the base of job {}", place.job);
            let base = git::snapshot(&top, &message).map_err(worktree_failed)?;
            // The branch the result is committed onto at the end; none when
            // the person had no branch checked out.
            let branch =
                git::git(&place.project, &["symbolic-ref", "-q", "HEAD"]).unwrap_or_default();
            let path = place.dir.join(START_BRANCH_FILE);
            fs::write(&path, format!("{branch}\n")).map_err(|source| Error::Io { path, source })?;
            let base_ref = format!("refs/super-code/{}/base", place.job);
            git::git(&top, &["update-ref", &base_ref, &base]).map_err(worktree_failed)?;
            store.set_job(&place.job, JobField::Base, &base)?;
            base
        }
    };
    store.set_job(&place.job, JobField::Status, &"running")?;
    let started = start_each(place, store, &packets, config, &top, &base);
    if started.is_err() {
        // The job can be started again once the cause is gone: the packets
        // that did start are left out of that start.
        store.set_job(&place.job, JobField::Status, &"confirmed")?;
    }
    print_to_stdout(&started?)
}

/// Starts the orchestrator of each packet not yet started, in its own
/// worktree, and returns one JSON line for each packet.
fn start_each(
    place: &JobPlace,
    store: &Store,
    packets: &[PacketRecord],
    config: &str,
    top: &Path,
    base: &str,
) -> Result<String, Error> {
    let worktree_failed =
        |error: git::GitError| halt::raise(store, "worktree-failed", &error.to_string());
    let inside = place
        .project
        .strip_prefix(top)
        .unwrap_or(Path::new(""))
        .to_path_buf();
    let mut lines = String::new();
    for packet in packets {
        if let (Some(run), Some(tree)) = (packet.run_id, &packet.tree) {
            // Started by an earlier start that failed at a later packet.
            lines.push_str(&json!({"packet": packet.id, "run": run, "tree": tree}).to_string());
            lines.push('\n');
            continue;
        }
        let worktree = git::trees_root(top).join(&place.job).join(&packet.id);
        let branch = format!("super-code/{}/{}", place.job, packet.id);
        if !worktree.exists() {
            git::add_worktree(top, &worktree, &branch, base).map_err(worktree_failed)?;
        }
        store.set_packet(&packet.job, &packet.id, PacketField::Branch, &branch)?;
        let tree = match inside.as_os_str().is_empty() {
            true => worktree,
            false => worktree.join(&inside),
        };
        let run = start_one(place, store, packet, &tree, config, base)?;
        let tree_text = tree.display().to_string();
        store.set_packet(&packet.job, &packet.id, PacketField::Tree, &tree_text)?;
        store.set_packet(&packet.job, &packet.id, PacketField::RunId, &run)?;
        store.set_packet(&packet.job, &packet.id, PacketField::Status, &"running")?;
        lines.push_str(&json!({"packet": packet.id, "run": run, "tree": tree_text}).to_string());
        lines.push('\n');
    }
    Ok(lines)
}

/// Starts one orchestrator as a detached `super-code run`, and returns its
/// run id once it has recorded itself.
fn start_one(
    place: &JobPlace,
    store: &Store,
    packet: &PacketRecord,
    tree: &Path,
    config: &str,
    base: &str,
) -> Result<i64, Error> {
    let dir = PathBuf::from(&packet.dir);
    let io = |path: &Path| {
        let path = path.to_path_buf();
        move |source| Error::Io { path, source }
    };
    let fitted = fs::read_to_string(dir.join(FITTED_FILE)).map_err(io(&dir.join(FITTED_FILE)))?;
    let brief = place.dir.join(BRIEF_FILE);
    let prompt = format!(
        "{}\n\n{}",
        fitted.trim_end(),
        fixed_text(packet, &brief, tree)
    );
    let prompt_path = dir.join(PROMPT_FILE);
    fs::write(&prompt_path, prompt).map_err(io(&prompt_path))?;

    let (binary, path) = this_binary()?;
    let log = File::create(dir.join(LOG_FILE)).map_err(io(&dir.join(LOG_FILE)))?;
    let errors = File::create(dir.join(ERROR_FILE)).map_err(io(&dir.join(ERROR_FILE)))?;
    let store_folder = store
        .path()
        .parent()
        .unwrap_or(Path::new("."))
        .to_path_buf();
    let mut child = Command::new(&binary)
        .arg("run")
        .args(["--purpose", ORCHESTRATION, "--config", config])
        // As one argument: a label that starts with a dash is still a label.
        .arg(format!("--label={}", packet.label))
        .arg("--cwd")
        .arg(tree)
        .arg("--prompt-file")
        .arg(&prompt_path)
        .args(["--fit-prompt", "none"])
        .current_dir(tree)
        .env("SUPER_CODE_JOB", &packet.job)
        .env("SUPER_CODE_PACKET", &packet.dir)
        .env("SUPER_CODE_STORE", &store_folder)
        .env("SUPER_CODE_BASE", base)
        .env("PATH", path)
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(errors)
        // Its own group, so an interrupt of the lead's command does not stop it.
        .process_group(0)
        .spawn()
        .map_err(|source| Error::Spawn {
            binary: "super-code",
            source,
        })?;
    let started = Instant::now();
    loop {
        if let Some(run) = recorded_run(&dir.join(LOG_FILE)) {
            // The run goes on alone; its record is in the store.
            drop(child);
            return Ok(run);
        }
        let ended = child.try_wait().map_err(io(&binary))?;
        if ended.is_some() || started.elapsed() > START_LIMIT {
            let mut text = String::new();
            let read = File::open(dir.join(ERROR_FILE))
                .and_then(|mut file| file.read_to_string(&mut text));
            drop(read);
            let problem = format!(
                "the orchestrator of {} did not start: {}",
                packet.id,
                text.trim().replace('\n', " ")
            );
            return Err(job_error(&place.job, &problem));
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// This very binary, and a PATH that has its folder first: an agent and the
/// agents it starts call `super-code` by name, installed or not.
///
/// # Errors
/// [`Error::Io`] when the binary or the PATH cannot be known.
pub(super) fn this_binary() -> Result<(PathBuf, std::ffi::OsString), Error> {
    let binary = std::env::current_exe().map_err(|source| Error::Io {
        path: PathBuf::from("super-code"),
        source,
    })?;
    let mut path: Vec<PathBuf> =
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect();
    if let Some(folder) = binary.parent() {
        path.insert(0, folder.to_path_buf());
    }
    let path = std::env::join_paths(path).map_err(|error| Error::Io {
        path: binary.clone(),
        source: std::io::Error::other(error),
    })?;
    Ok((binary, path))
}

/// The run id of the `started` event at the head of a run's output.
pub(super) fn recorded_run(log: &Path) -> Option<i64> {
    let text = fs::read_to_string(log).ok()?;
    let first: serde_json::Value = serde_json::from_str(text.lines().next()?).ok()?;
    first["run"].as_i64()
}
