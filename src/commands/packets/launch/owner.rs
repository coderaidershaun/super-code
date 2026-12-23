//! Provides detached owner launches, to support packet recovery so that a
//! new owner inherits the worktree, original brief and earlier sessions.

use std::fs::{self, File};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use super::{JobPlace, Launch, job_error};
use crate::commands::run::{ORCHESTRATION, handoff, this_binary};
use crate::error::Error;
use crate::packets::{BRIEF_FILE, FITTED_FILE, VALIDATION_FILE};
use crate::store::{PacketRecord, Store};

/// The prompt each orchestrator is started with, kept in its packet.
const PROMPT_FILE: &str = "prompt.md";
/// What the detached run prints, kept in its packet.
const LOG_FILE: &str = "run.jsonl";
const ERROR_FILE: &str = "run.stderr";
/// How long a detached run may take to record itself.
const START_LIMIT: Duration = Duration::from_secs(120);
/// What an orchestrator started in the worktree of an earlier one is told.
const EARLIER: &str = "\n\nAn earlier orchestrator of this job ended before `super-code check done` \
     accepted its work. Its work so far is in your worktree: read it (`git status`, `git diff`) \
     and carry on from it.";

/// The fixed text every orchestrator gets after its fitted job: the limits
/// super-code holds, then the policy, which says how to orchestrate. The
/// orchestrator writes none of the work, so the judge is never its author.
fn fixed_text(
    packet: &PacketRecord,
    brief: &Path,
    tree: &Path,
    (policy, again): (&str, bool),
) -> String {
    let earlier = if again { EARLIER } else { "" };
    format!(
        "\
## How this job runs

You are the orchestrator of this job. Agents do the work. You start them, read their work, and judge it against the validation file. You do not write the work yourself; a small fix also goes to a worker, by resuming its run.{earlier}

Files:
- Validation: {packet}/{VALIDATION_FILE}. Do not change it.
- The whole request, for context only: {brief}.
- Your worktree: {tree}. All work happens in it.

Rules:
- [ ] Start every agent with `super-code run`, as the policy below says. Do not use the sub-agent tool of your own harness.
- [ ] Record your pattern once, before the first agent: `super-code check pattern <pattern> --step <n> --reason \"<why>\"`, where n is the number of the step of `## Choose` that settled it.

Loop:
1. Read `super-code sessions <JOB> --include-lead` and `super-code show <RUN>` for prior results. Start or resume only outstanding work.
2. When they end, run `super-code check run`. Super-code runs every check that has a command.
3. For each check without a command, read the work. IF it passes, THEN run `super-code check pass <ID> --evidence \"<path:line, or command and output>\"`.
4. IF a must fails, THEN give the failure back, as the policy says. Go to step 2.
5. IF a negotiable cannot pass, THEN run `super-code check fail <ID> --reason \"<why>\"`. Continue.
6. Wait for workers to exit. Inspect and merge the selected writer trees. Run `super-code check done`. IF it lists open checks, THEN go to step 2.
Do this loop UNTIL `super-code check done` accepts the job, OR a must is blocked.

Stops:
- IF a provider limit interrupts work, THEN keep every checkout and report the run ID, paths and remaining check. Stop without retrying or blocking a must.
- IF you know that a must cannot pass, THEN run `super-code check block <ID> --reason \"<why>\"`, and stop. The loop.on_block setting determines whether other packets stop too.
- IF super-code says that a must is blocked, THEN stop.
- IF super-code prints a line that starts with `super-code HALT:`, THEN stop at once, and end with that line.

Each `check` command prints a meter: the time, runs, tokens and cost of this job so far.

When `super-code check done` accepts the job, end with the report the policy asks for, what changed, and the reason for each negotiable that was not met.

# The policy

{policy}",
        packet = packet.dir,
        brief = brief.display(),
        tree = tree.display(),
        policy = policy.trim_end(),
    )
}

/// Starts one orchestrator as a detached `super-code run`, and returns its
/// run id once it has recorded itself.
pub(super) fn start_one(
    place: &JobPlace,
    store: &Store,
    packet: &PacketRecord,
    tree: &Path,
    launch: &Launch<'_>,
    base: &str,
) -> Result<i64, Error> {
    let dir = PathBuf::from(&packet.dir);
    let again = packet.run_id.is_some();
    let io = |path: &Path| {
        let path = path.to_path_buf();
        move |source| Error::Io { path, source }
    };
    let fitted = fs::read_to_string(dir.join(FITTED_FILE)).map_err(io(&dir.join(FITTED_FILE)))?;
    let brief = place.dir.join(BRIEF_FILE);
    let mut prompt = format!(
        "{}\n\n{}",
        fitted.trim_end(),
        fixed_text(packet, &brief, tree, (launch.policy, again))
    );
    if again {
        prompt.push_str(&handoff(store, packet)?);
    }
    let prompt_path = dir.join(PROMPT_FILE);
    fs::write(&prompt_path, prompt).map_err(io(&prompt_path))?;

    let (binary, path) = this_binary()?;
    let log = File::create(dir.join(LOG_FILE)).map_err(io(&dir.join(LOG_FILE)))?;
    let errors = File::create(dir.join(ERROR_FILE)).map_err(io(&dir.join(ERROR_FILE)))?;
    let mut command = Command::new(&binary);
    command
        .arg("run")
        .arg(format!("--packet-owner={}", packet.run_id.unwrap_or(0)));
    if let Some(previous) = packet.run_id {
        command.arg("--resume").arg(previous.to_string());
        let prior = store.run(Some(previous))?;
        if launch.fresh || packet.status != "paused" || prior.session_id.is_none() {
            command.arg("--fresh");
        }
    } else {
        command.args(["--purpose", ORCHESTRATION, "--config", launch.config]);
    }
    let mut child = command
        // As one argument: a label that starts with a dash is still a label.
        .arg(format!("--label={}", packet.label))
        .arg("--cwd")
        .arg(tree)
        .arg("--prompt-file")
        .arg(&prompt_path)
        .args(["--fit-prompt", "append"])
        .current_dir(tree)
        .env("SUPER_CODE_JOB", &packet.job)
        .env("SUPER_CODE_PACKET", &packet.dir)
        .envs(store.child_environment())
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
        let ended = child.try_wait().map_err(io(&binary))?;
        // The committed claim is authoritative even if the recorder exits
        // before writing its first event or the log cannot be read.
        if let Some(run) = store.packet_by_dir(&packet.dir)?.and_then(|now| now.run_id)
            && Some(run) != packet.run_id
        {
            return Ok(run);
        }
        if ended.is_some() || started.elapsed() > START_LIMIT {
            if ended.is_none() {
                child.kill().map_err(io(&binary))?;
                child.wait().map_err(io(&binary))?;
            }
            let text =
                fs::read_to_string(dir.join(ERROR_FILE)).map_err(io(&dir.join(ERROR_FILE)))?;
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
