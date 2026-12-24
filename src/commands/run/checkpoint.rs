//! Provides a durable record of an unfinished workflow step, to support
//! restarting the CLI so that an abandoned turn leaves its checkout intact.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{MEND, PLAN, Plan};
use crate::error::Error;
use crate::store::{Session, Store};

const FILE: &str = "pending-run.json";
pub(in crate::commands) const LEAD_LAUNCH: &str = "SUPER_CODE_LEAD_LAUNCH";

/// One job lock admits only one managed step in this folder. Record its
/// intent before spawning, then use the run directory to recover its outcome
/// even when the recorder outlived the command that started it.
#[derive(Serialize, Deserialize)]
pub(in crate::commands) struct Checkpoint {
    pub(in crate::commands) job: String,
    pub(in crate::commands) name: String,
    pub(in crate::commands) label: String,
    pub(in crate::commands) purpose: String,
    pub(in crate::commands) config: String,
    pub(in crate::commands) project: PathBuf,
    pub(in crate::commands) prompt: String,
    pub(in crate::commands) after: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::commands) launch: Option<String>,
}

fn io(path: &Path) -> impl Fn(std::io::Error) -> Error + '_ {
    move |source| Error::Io {
        path: path.to_owned(),
        source,
    }
}

impl Checkpoint {
    pub(super) fn managed_only(job: &str, plan: &Plan) -> Error {
        if plan.step.as_deref() == Some(PLAN) {
            return Error::CheckRefused {
                reason: format!(
                    "only the master can restart the code-lead. Use `super-code master launch <MASTER> --retry {job}`"
                ),
            };
        }
        let command = if plan.step.as_deref() == Some(MEND) {
            "packets verify"
        } else {
            "clean"
        };
        Error::CheckRefused {
            reason: format!(
                "continue this assignment with `super-code {command} {job}` so the workflow can check and record the result"
            ),
        }
    }

    /// A launcher can exit after spawning its recorder but before that
    /// recorder registers. Only one child may take the next saved turn.
    pub(super) fn claim(
        store: &Store,
        plan: &Plan,
        after: i64,
        previous: Option<i64>,
    ) -> Result<fs::File, Error> {
        let job = plan.job.as_deref().ok_or_else(|| Error::CheckRefused {
            reason: "a checkpoint requires a job".to_owned(),
        })?;
        let changed = || Self::managed_only(job, plan);
        let record = store.job(job)?.ok_or_else(changed)?;
        let (directory, allowed) = match plan.step.as_deref() {
            Some(PLAN) => {
                if plan.purpose != crate::commands::start::LEAD
                    || store.master_for_job(job)?.is_none()
                {
                    return Err(changed());
                }
                (PLAN, crate::commands::master::can_supervise(&record.status))
            }
            Some(MEND) => ("verify", record.status == "merged"),
            _ => ("clean", record.status == "cleaning"),
        };
        if !allowed || plan.packet.is_some() {
            return Err(changed());
        }
        let folder = Path::new(&record.dir).join(directory);
        let lock = Self::lock(&folder)?;
        let pending = Self::read(&folder)?.ok_or_else(changed)?;
        if directory == PLAN
            && (pending.launch.is_none()
                || pending.launch != std::env::var(LEAD_LAUNCH).ok()
                || !crate::commands::master::revisions::matches_launch(
                    Path::new(&record.dir),
                    pending.launch.as_deref(),
                )?)
        {
            return Err(Error::CheckRefused {
                reason: format!(
                    "another launch replaced this code-lead. Inspect `super-code resume {job}`"
                ),
            });
        }
        if pending.after != after
            || pending.job != job
            || pending.config != plan.config
            || pending.project != plan.cwd
            || pending.purpose != plan.purpose
            || plan.label.as_ref() != Some(&pending.label)
        {
            return Err(changed());
        }
        super::roster::require_idle(store, job)?;
        let sessions = store.sessions(job)?;
        if let Some(parent) = crate::halt::calling_run()
            && (directory == PLAN
                || !sessions
                    .iter()
                    .any(|run| run.run == parent && run.status == "running" && super::is_lead(run)))
        {
            return Err(changed());
        }
        if pending.turns(&sessions).last().map(|run| run.run) != previous {
            return Err(changed());
        }
        Ok(lock)
    }

    /// Serialize writer registration and the cleanup gate. A validation
    /// command may itself try to start work, so contention must not block.
    pub(in crate::commands) fn lock(folder: &Path) -> Result<fs::File, Error> {
        crate::store::place::try_lock_folder(folder)?.ok_or_else(|| Error::CheckRefused {
            reason: "the workflow checkout is busy. Retry after the current operation ends"
                .to_owned(),
        })
    }

    /// Once an owner exits, only a managed continuation may record a
    /// judgement or start a cleanup worker in this checkout.
    pub(in crate::commands) fn cleanup(
        folder: &Path,
        job: &str,
        sessions: &[Session],
        owner: Option<i64>,
    ) -> Result<Self, Error> {
        if let Some(saved) = Self::read(folder)?
            && saved.job == job
            && saved.purpose == super::CLEAN_ORCHESTRATION
            && saved
                .turns(sessions)
                .last()
                .is_some_and(|turn| Some(turn.run) == owner && turn.status == "running")
        {
            return Ok(saved);
        }
        Err(Error::CheckRefused {
            reason: format!("only the clean-up orchestrator of job {job} records its clean-up"),
        })
    }

    /// All worker calls of this assignment, including earlier turns.
    pub(in crate::commands) fn workers<'a>(&self, sessions: &'a [Session]) -> Vec<&'a Session> {
        self.turns(sessions)
            .into_iter()
            .flat_map(|owner| {
                super::roster::family(sessions, owner.run)
                    .into_iter()
                    .skip(1)
            })
            .collect()
    }

    pub(in crate::commands) fn read(folder: &Path) -> Result<Option<Self>, Error> {
        read_record(&folder.join(FILE))
    }

    pub(in crate::commands) fn save(&self, folder: &Path) -> Result<(), Error> {
        save_record(&folder.join(FILE), self)
    }

    pub(in crate::commands) fn complete(folder: &Path) -> Result<(), Error> {
        let path = folder.join(FILE);
        fs::remove_file(&path).map_err(io(&path))
    }

    /// A label alone is reusable, including by a worker. Match the recorded
    /// project and purpose. A managed turn starts from the host or its code-lead.
    pub(in crate::commands) fn turns<'a>(&self, sessions: &'a [Session]) -> Vec<&'a Session> {
        sessions
            .iter()
            .filter(|run| {
                run.run > self.after
                    && run.parent.is_none_or(|id| {
                        sessions
                            .iter()
                            .any(|parent| parent.run == id && super::is_lead(parent))
                    })
                    && run.packet.is_none()
                    && run.purpose == self.purpose
                    && run.label.as_ref() == Some(&self.label)
                    && self.project == Path::new(&run.cwd)
            })
            .collect()
    }
}

/// A missing record starts a new step. Corruption must leave the existing work alone.
pub(in crate::commands) fn read_record<T: serde::de::DeserializeOwned>(
    path: &Path,
) -> Result<Option<T>, Error> {
    let data = match fs::read(path) {
        Ok(data) => data,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io(path)(error)),
    };
    serde_json::from_slice(&data)
        .map(Some)
        .map_err(|error| io(path)(std::io::Error::other(error)))
}

/// A killed writer leaves either the previous record or a complete replacement.
pub(in crate::commands) fn save_record(path: &Path, record: &impl Serialize) -> Result<(), Error> {
    let data =
        serde_json::to_vec(record).map_err(|error| io(path)(std::io::Error::other(error)))?;
    save_bytes(path, &data)
}

pub(in crate::commands) fn save_bytes(path: &Path, data: &[u8]) -> Result<(), Error> {
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&temp).map_err(io(&temp))?;
    file.write_all(data)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&temp, path))
        .map_err(|source| {
            // Preserve the original write error even if the temporary file is gone.
            let _ = fs::remove_file(&temp);
            io(path)(source)
        })
}
