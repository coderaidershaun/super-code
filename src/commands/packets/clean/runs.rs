//! Provides managed agent runs, to support recovery so that cleanup
//! and repairs can reuse completed work after a parent process exits.

use std::fs::{self, File};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use super::super::JobPlace;
use super::super::merge::project_in;
use super::Cleanup;
use crate::commands::run::this_binary;
use crate::commands::run::{Checkpoint, family, require_idle, step_work};
use crate::error::Error;
use crate::halt;
use crate::store::{Session, Store};

/// The completed turn and every attempt that contributed to it. A failure
/// returns an error instead, leaving the checkpoint and files in place.
pub(in crate::commands::packets) struct Ran {
    pub(in crate::commands::packets) run: i64,
    pub(in crate::commands::packets) attempts: Vec<i64>,
}

/// Owner retries inherit the worker cap. An interrupted worker can still
/// finish its original assignment, and fitting a prompt costs no worker slot.
pub(in crate::commands) fn require_worker_slot(
    workers: &[&Session],
    most: usize,
) -> Result<(), Error> {
    let started = workers
        .iter()
        .filter(|worker| {
            worker.interruption.is_none()
                && worker.step.as_deref() != Some(crate::commands::decision::step::FIT_PROMPT)
        })
        .count();
    if started < most {
        return Ok(());
    }
    Err(Error::CheckRefused {
        reason: format!(
            "the clean-up has started {started} runs, the most clean.max_runs allows. \
             If another worker is required, ask the project owner to raise clean.max_runs \
             in config-orchestration.yaml before retrying cleanup"
        ),
    })
}

fn outcome(pending: &Checkpoint, sessions: &[Session]) -> Result<Option<Ran>, Error> {
    let turns = pending.turns(sessions);
    let Some(last) = turns.last() else {
        return Ok(None);
    };
    let interrupted = step_work(sessions, last.run).interruption();
    if last.status != "completed" || interrupted.is_some() {
        let run = interrupted.unwrap_or(last);
        let command = if last.step.as_deref() == Some(crate::commands::run::MEND) {
            "packets verify"
        } else {
            "clean"
        };
        return Err(Error::Paused {
            job: pending.job.clone(),
            run: run.run,
            reason: run.interruption.map_or(
                if run.status == "killed" {
                    "killed"
                } else {
                    "failed"
                },
                |reason| reason.as_str(),
            ),
            command,
        });
    }
    Ok(Some(Ran {
        run: last.run,
        attempts: turns.iter().map(|turn| turn.run).collect(),
    }))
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
    pub(in crate::commands::packets) outstanding: Option<String>,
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
    tree: &Path,
    name: &str,
    purpose: (&str, Option<&str>),
    prompt: &str,
    outstanding: Option<String>,
) -> Result<Ran, Error> {
    let setting = Setting {
        place: cleanup.place,
        store: cleanup.store,
        config: cleanup.config,
        top: &cleanup.top,
        base: &cleanup.base,
        folder: &cleanup.folder,
        outstanding,
    };
    let label = format!("clean {name} of job {}", cleanup.place.job);
    run_in(
        &setting,
        tree,
        (name, &label),
        purpose,
        prompt,
        cleanup.settings.minutes * 60,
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
    let job = &cleanup.place.job;
    let project = project_in(tree, cleanup.place, cleanup.top);
    let project = fs::canonicalize(&project).map_err(io(&project))?;
    let sessions = cleanup.store.sessions(job)?;
    let pending = match Checkpoint::read(cleanup.folder)? {
        Some(saved) => {
            if saved.job != *job
                || saved.project != project
                || saved.name != name
                || saved.purpose != purpose
                || saved.label != label
                || saved.config != cleanup.config
            {
                return Err(super::super::job_error(
                    job,
                    "the pending step needs its original checkout, profile and assignment",
                ));
            }
            // If the caller died after its agent finished, collect the
            // existing result rather than running that agent twice.
            match outcome(&saved, &sessions) {
                Ok(Some(completed)) if cleanup.outstanding.is_none() => return Ok(completed),
                Ok(_) | Err(Error::Paused { .. }) => saved,
                Err(error) => return Err(error),
            }
        }
        None => {
            let pending = Checkpoint {
                job: job.clone(),
                name: name.to_owned(),
                label: label.to_owned(),
                purpose: purpose.to_owned(),
                config: cleanup.config.to_owned(),
                project: project.clone(),
                prompt: prompt.to_owned(),
                after: sessions.last().map_or(0, |last| last.run),
                launch: None,
            };
            pending.save(cleanup.folder)?;
            pending
        }
    };
    cleanup.store.require_job_slot(job)?;
    let (binary, path) = this_binary()?;
    let mut command = Command::new(binary);
    crate::commands::run::guard_launch(&mut command, cleanup.store, job)?;
    command
        .arg("run")
        .arg("--checkpoint-after")
        .arg(pending.after.to_string());
    let mut prompt = pending.prompt.clone();
    if let Some(previous) = pending.turns(&sessions).last() {
        require_idle(cleanup.store, job)?;
        command.arg("--resume").arg(previous.run.to_string());
        prompt.push_str(&format!(
            "\n\nContinue the interrupted step from run {}. Use `super-code sessions {job}` to find all prior agents, \
             `super-code show <RUN>` to review their results, `super-code inbox --peek <RUN>` for pending notes and `git status` for edits. \
             Preserve existing edits and finish only outstanding work.\n", previous.run
        ));
        if let Some(outstanding) = &cleanup.outstanding {
            prompt.push_str(outstanding);
        }
    } else {
        command.args(["--purpose", purpose, "--config", cleanup.config]);
        if let Some(step) = step {
            command.args(["--step", step]);
        }
    }
    let prompt_path = file("md");
    fs::write(&prompt_path, prompt).map_err(io(&prompt_path))?;
    let log = File::create(file("jsonl")).map_err(io(&file("jsonl")))?;
    let errors = File::create(file("stderr")).map_err(io(&file("stderr")))?;
    let status = command
        .args(["--label", label])
        .arg("--cwd")
        .arg(&project)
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
    cleanup.store.close_abandoned_runs()?;
    let after = cleanup.store.sessions(job)?;
    let launched = pending.turns(&after).last().map(|run| run.run);
    if launched.is_none() || launched == pending.turns(&sessions).last().map(|run| run.run) {
        if let Some(stop) = cleanup.store.run_stop(job, None, 0, None)? {
            return Err(super::super::job_error(job, stop.reason()));
        }
        cleanup.store.require_job_slot(job)?;
        // A sibling may have finished between the child's refusal and our
        // slot check. Keep the checkpoint ready for the next attempt.
        if status.code() == Some(i32::from(crate::commands::run::DEFERRED_EXIT)) {
            return Err(super::super::job_error(
                job,
                "the master was at its job limit when the run tried to start. Retry this step",
            ));
        }
        let said = fs::read_to_string(file("stderr")).unwrap_or_default();
        let message = format!(
            "the run {name} of job {} did not start ({status}): {}",
            cleanup.place.job,
            said.trim().replace('\n', " ")
        );
        return Err(halt::raise(cleanup.store, "clean-run-failed", &message));
    }
    outcome(&pending, &after)?
        .ok_or_else(|| super::super::job_error(job, "the recorded turn is missing"))
}

/// How long a run that was told to stop is waited for: it ends its vendor
/// and the tools the vendor started first.
const STOP_WAIT: Duration = Duration::from_secs(30);

/// The parent CLI may have died before draining a failed cleanup. Only
/// workers under the last recorded, ended owner belong to that cleanup.
pub(super) fn drain_previous(place: &JobPlace, store: &Store) -> Result<(), Error> {
    let folder = place.dir.join("clean");
    let Some(saved) = Checkpoint::read(&folder)? else {
        return Ok(());
    };
    if saved.purpose != super::orchestrate::CLEAN_ORCHESTRATION || saved.job != place.job {
        return Ok(());
    }
    store.close_abandoned_runs()?;
    let sessions = store.sessions(&place.job)?;
    if let Some(owner) = saved.turns(&sessions).last()
        && owner.status != "running"
    {
        let (_, live) = stop_below(place, store, owner.run)?;
        if !live.is_empty() {
            return Err(super::super::job_error(
                &place.job,
                &format!(
                    "cleanup is still stopping runs {live:?}. Inspect `super-code sessions {}`",
                    place.job
                ),
            ));
        }
    }
    Ok(())
}

/// Stop every worker of this cleanup through its own recorder. A missing
/// recorder cannot acknowledge a stop, so the checkout stays reserved until
/// its vendor group has also gone.
pub(super) fn stop_below(
    place: &JobPlace,
    store: &Store,
    run: i64,
) -> Result<(Vec<i64>, Vec<i64>), Error> {
    let job = &place.job;
    let folder = place.dir.join("clean");
    let deadline = Instant::now() + STOP_WAIT;
    // Finish any in-flight writer registration before taking the first
    // snapshot. After this point the exited owner cannot admit more work.
    let _lock = loop {
        if let Some(lock) = crate::store::place::try_lock_folder(&folder)? {
            break lock;
        }
        if Instant::now() >= deadline {
            return Err(super::super::job_error(
                job,
                "the clean-up folder is still busy",
            ));
        }
        thread::sleep(Duration::from_millis(100));
    };
    let mut requested = Vec::new();
    loop {
        store.close_abandoned_runs()?;
        let sessions = store.sessions(job)?;
        let live: Vec<_> = family(&sessions, run)
            .into_iter()
            .filter(|worker| worker.run != run && worker.status == "running")
            .map(|worker| worker.run)
            .collect();
        for &worker in &live {
            if !requested.contains(&worker) {
                store.stop_worker(job, worker)?;
                requested.push(worker);
            }
        }
        if live.is_empty() || Instant::now() >= deadline {
            return Ok((requested, live));
        }
        thread::sleep(Duration::from_millis(200));
    }
}
