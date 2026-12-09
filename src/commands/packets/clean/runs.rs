//! Provides the runs super-code starts itself at a job's end, each a `super-code run` it
//! waits for, to support the clean-up's orchestrator, the apply's resolver and the fix of a
//! must that fails on the merged tree on any vendor so that every such run is recorded,
//! timed and costed like any other run.

use std::fs::{self, File};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use super::super::JobPlace;
use super::super::merge::project_in;
use super::super::start::{recorded_run, this_binary};
use super::Cleanup;
use crate::error::Error;
use crate::halt;
use crate::store::Store;

/// How a run ended.
pub(in crate::commands::packets) struct Ran {
    pub(in crate::commands::packets) run: i64,
    pub(in crate::commands::packets) completed: bool,
    pub(in crate::commands::packets) status: String,
}

/// What a run that super-code starts itself works with.
pub(in crate::commands::packets) struct Setting<'a> {
    pub(in crate::commands::packets) place: &'a JobPlace,
    pub(in crate::commands::packets) store: &'a Store,
    pub(in crate::commands::packets) config: &'a str,
    /// The top of the person's repository.
    pub(in crate::commands::packets) top: &'a Path,
    pub(in crate::commands::packets) base: &'a str,
    /// Where the run's prompt, output and errors are kept.
    pub(in crate::commands::packets) folder: &'a Path,
}

/// Runs one agent turn to its end and returns its record. Its prompt, output
/// and errors are kept in the job's clean-up folder as `<name>.md`, `.jsonl`
/// and `.stderr`.
///
/// # Errors
/// The open halt, the halt `clean-run-failed` when the run did not start (a
/// skill or vendor missing, a refused model), and the errors of files and the store.
pub(super) fn run_agent(
    cleanup: &Cleanup<'_>,
    name: &str,
    purpose: &str,
    prompt: &str,
    seconds: u64,
) -> Result<Ran, Error> {
    run_agent_in(
        cleanup,
        &cleanup.tree,
        name,
        (purpose, None),
        prompt,
        seconds,
    )
}

/// As [`run_agent`], in the worktree `tree` instead of the job's merged one,
/// recorded with the workflow's `step` when it has one.
///
/// # Errors
/// As [`run_agent`].
pub(super) fn run_agent_in(
    cleanup: &Cleanup<'_>,
    tree: &Path,
    name: &str,
    (purpose, step): (&str, Option<&str>),
    prompt: &str,
    seconds: u64,
) -> Result<Ran, Error> {
    let setting = Setting {
        place: cleanup.place,
        store: cleanup.store,
        config: cleanup.config,
        top: &cleanup.top,
        base: &cleanup.base,
        folder: &cleanup.folder,
    };
    let label = format!("clean {name} of job {}", cleanup.place.job);
    run_in(
        &setting,
        tree,
        (name, &label),
        (purpose, step),
        prompt,
        seconds,
    )
}

/// One agent turn in `tree`, run to its end: its files are named `name`, and
/// `label` is what a view shows for it; `step` names the workflow's step of an
/// agent super-code starts for its own reason, such as `mend`.
///
/// # Errors
/// As [`run_agent`].
pub(in crate::commands::packets) fn run_in(
    cleanup: &Setting<'_>,
    tree: &Path,
    (name, label): (&str, &str),
    (purpose, step): (&str, Option<&str>),
    prompt: &str,
    seconds: u64,
) -> Result<Ran, Error> {
    halt::refuse_if_open(cleanup.store)?;
    let file = |extension: &str| cleanup.folder.join(format!("{name}.{extension}"));
    let io = |path: &Path| {
        let path = path.to_path_buf();
        move |source| Error::Io { path, source }
    };
    let prompt_path = file("md");
    fs::write(&prompt_path, prompt).map_err(io(&prompt_path))?;
    let log = File::create(file("jsonl")).map_err(io(&file("jsonl")))?;
    let errors = File::create(file("stderr")).map_err(io(&file("stderr")))?;
    let (binary, path) = this_binary()?;
    // The project's folder holds its configs, and is where the orchestrators
    // worked: it is the worktree unless the project is inside a larger repository.
    let project = project_in(tree, cleanup.place, cleanup.top);
    let mut command = Command::new(&binary);
    command.arg("run");
    command
        .args(["--purpose", purpose, "--config", cleanup.config])
        .args(["--label", label])
        .arg("--cwd")
        .arg(&project);
    if let Some(step) = step {
        command.args(["--step", step]);
    }
    let status = command
        .args(["--timeout", &seconds.to_string()])
        .arg("--prompt-file")
        .arg(&prompt_path)
        .current_dir(&project)
        .env("SUPER_CODE_JOB", &cleanup.place.job)
        .envs(cleanup.store.child_environment())
        .env("SUPER_CODE_BASE", cleanup.base)
        .env("PATH", path)
        // The clean-up is no build orchestrator's worker.
        .env_remove("SUPER_CODE_PACKET")
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(errors)
        .status()
        .map_err(|source| Error::Spawn {
            binary: "super-code",
            source,
        })?;
    halt::refuse_if_open(cleanup.store)?;
    let Some(run) = recorded_run(&file("jsonl")) else {
        let said = fs::read_to_string(file("stderr")).unwrap_or_default();
        let message = format!(
            "the run {name} of job {} did not start ({status}): {}",
            cleanup.place.job,
            said.trim().replace('\n', " ")
        );
        return Err(halt::raise(cleanup.store, "clean-run-failed", &message));
    };
    let record = cleanup.store.run(Some(run))?;
    Ok(Ran {
        run,
        completed: record.status == "completed",
        status: record.status,
    })
}

/// How long a run that was told to stop is waited for: it ends its vendor
/// and the tools the vendor started first.
const STOP_WAIT: Duration = Duration::from_secs(30);

/// True when process `pid` runs this program. A recorder that was killed
/// leaves its record open, and its number may by now be another program's.
fn is_recorder(pid: i64) -> bool {
    let own = std::env::current_exe().ok();
    let Some(own) = own.as_deref().and_then(Path::file_name) else {
        return false;
    };
    Command::new("ps")
        .args(["-o", "comm=", "-p", &pid.to_string()])
        .output()
        .is_ok_and(|ps| {
            let command = String::from_utf8_lossy(&ps.stdout);
            Path::new(command.trim()).file_name() == Some(own)
        })
}

/// Stops every run still at work below `run`, the agents it started and
/// theirs, and returns them, and with them those that did not stop in time.
/// The run above them has ended, so nobody reads what they would still
/// write. Each is told as a person's interrupt tells it, so it ends its
/// vendor and keeps its record.
///
/// # Errors
/// The errors of the store.
pub(super) fn stop_below(cleanup: &Cleanup<'_>, run: i64) -> Result<(Vec<i64>, Vec<i64>), Error> {
    let store = cleanup.store;
    let live = || -> Result<Vec<(i64, i64)>, Error> {
        store.close_abandoned_runs()?;
        Ok(super::report::below(store, run)?
            .iter()
            .filter(|below| below.status == "running" && is_recorder(below.recorder_pid))
            .map(|below| (below.run, below.recorder_pid))
            .collect())
    };
    let ids = |runs: Vec<(i64, i64)>| runs.into_iter().map(|(run, _)| run).collect();
    let found = live()?;
    for (_, pid) in &found {
        let _ = Command::new("kill")
            .args(["-s", "TERM", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let deadline = Instant::now() + STOP_WAIT;
    let mut still = found.clone();
    while !still.is_empty() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(200));
        still = live()?;
    }
    Ok((ids(found), ids(still)))
}
