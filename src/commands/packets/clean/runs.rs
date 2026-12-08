//! Provides the runs the clean-up starts itself, each a `super-code run` it waits for,
//! to support its orchestrator and the apply's resolver on any vendor so that every such
//! run is recorded, timed and costed like any other run.

use std::fs::{self, File};
use std::path::Path;
use std::process::{Command, Stdio};

use super::super::merge::project_in;
use super::super::start::{recorded_run, this_binary};
use super::Cleanup;
use crate::error::Error;
use crate::halt;

/// How a run ended.
pub(super) struct Ran {
    pub(super) run: i64,
    pub(super) completed: bool,
    pub(super) status: String,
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
    run_agent_in(cleanup, &cleanup.tree, name, purpose, prompt, seconds)
}

/// As [`run_agent`], in the worktree `tree` instead of the job's merged one.
///
/// # Errors
/// As [`run_agent`].
pub(super) fn run_agent_in(
    cleanup: &Cleanup<'_>,
    tree: &Path,
    name: &str,
    purpose: &str,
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
    let project = project_in(tree, cleanup.place, &cleanup.top);
    let mut command = Command::new(&binary);
    command.arg("run");
    let label = format!("clean {name} of job {}", cleanup.place.job);
    command
        .args(["--purpose", purpose, "--config", cleanup.config])
        .args(["--label", &label])
        .arg("--cwd")
        .arg(&project);
    let store_folder = cleanup.store.path().parent().unwrap_or(Path::new("."));
    let status = command
        .args(["--timeout", &seconds.to_string()])
        .arg("--prompt-file")
        .arg(&prompt_path)
        .current_dir(&project)
        .env("SUPER_CODE_JOB", &cleanup.place.job)
        .env("SUPER_CODE_STORE", store_folder)
        .env("SUPER_CODE_BASE", &cleanup.base)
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
            "the clean-up run {name} of job {} did not start ({status}): {}",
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
