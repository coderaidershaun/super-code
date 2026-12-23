//! Provides detached launches, to support losing the parent CLI so that the
//! recorded owner remains the authority even when its output was never read.

use std::fs::{self, File};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::error::Error;
use crate::store::Store;

const START_LIMIT: Duration = Duration::from_secs(120);
const GENERATION: &str = "SUPER_CODE_MASTER_GENERATION";

/// Keep the original launch generation through every nested recorder. If a
/// parent dies during startup, a later resume must not revive its command.
pub(in crate::commands) fn generation(
    store: &Store,
    job: Option<&str>,
) -> Result<Option<i64>, Error> {
    let Some(job) = job else { return Ok(None) };
    if let Some(value) = std::env::var_os(GENERATION) {
        return value
            .to_str()
            .and_then(|text| text.parse::<i64>().ok())
            .map(Some)
            .ok_or_else(|| Error::Job {
                job: job.to_owned(),
                problem: "invalid master generation".to_owned(),
            });
    }
    let Some(id) = store.master_for_job(job)? else {
        return Ok(None);
    };
    let master = store.master(id)?.ok_or_else(|| Error::Job {
        job: job.to_owned(),
        problem: "the assigned master is missing".to_owned(),
    })?;
    if master.stopped {
        return Err(Error::Job {
            job: job.to_owned(),
            problem: "the master paused this job".to_owned(),
        });
    }
    Ok(Some(master.generation))
}

pub(in crate::commands) fn guard_launch(
    command: &mut Command,
    store: &Store,
    job: &str,
) -> Result<(), Error> {
    if let Some(version) = generation(store, Some(job))? {
        command.env(GENERATION, version.to_string());
    }
    Ok(())
}

pub(super) fn inherit(generation: Option<i64>, environment: &mut Vec<(String, String)>) {
    if let Some(version) = generation {
        environment.push((GENERATION.to_owned(), version.to_string()));
    }
}

pub(in crate::commands) struct Detached<'a> {
    pub(in crate::commands) job: &'a str,
    pub(in crate::commands) folder: &'a Path,
    pub(in crate::commands) agent: String,
}

impl Detached<'_> {
    pub(in crate::commands) fn start(
        &self,
        store: &Store,
        command: &mut Command,
        launch_lock: Option<File>,
        registered: impl Fn(u32) -> Result<Option<i64>, Error>,
    ) -> Result<i64, Error> {
        guard_launch(command, store, self.job)?;
        let errors = self.folder.join("run.stderr");
        let log = |path: &Path| {
            crate::commands::links::check_destination(self.folder, path)?;
            File::create(path).map_err(|source| Error::Io {
                path: path.to_owned(),
                source,
            })
        };
        let spawn = |source| Error::Spawn {
            binary: "super-code",
            source,
        };
        let mut child = command
            .stdin(Stdio::null())
            .stdout(log(&self.folder.join("run.jsonl"))?)
            .stderr(log(&errors)?)
            // An interrupt of the lead's shell must not reach this recorder.
            .process_group(0)
            .spawn()
            .map_err(spawn)?;
        // The child has its generation now. A fast code-lead may need
        // the job folder before our first poll of its registration.
        drop(launch_lock);
        let started = Instant::now();
        loop {
            let ended = crate::process::exited(&child).map_err(spawn)?;
            if let Some(run) = registered(child.id())? {
                if ended {
                    child.wait().map_err(spawn)?;
                }
                return Ok(run);
            }
            if ended || started.elapsed() > START_LIMIT {
                // A failed or stalled skill lookup can leave helpers behind.
                // The unreaped recorder still reserves this process group.
                crate::process::kill_group(&child).map_err(spawn)?;
                child.wait().map_err(spawn)?;
                if let Some(run) = registered(child.id())? {
                    return Ok(run);
                }
                let text = fs::read_to_string(&errors).map_err(|source| Error::Io {
                    path: errors,
                    source,
                })?;
                let detail = if ended {
                    text.trim()
                } else {
                    "registration timed out"
                };
                return Err(Error::Job {
                    job: self.job.to_owned(),
                    problem: format!(
                        "{} did not start: {}",
                        self.agent,
                        detail.replace('\n', " ")
                    ),
                });
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
}
