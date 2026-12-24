//! Provides master records, to support a change of host session so that the
//! original request, assignments and stop switch survive the session.

use super::rows::Row;
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Master {
    pub id: i64,
    pub request: String,
    pub config: String,
    pub root: String,
    pub stopped: bool,
    pub job_limit: i64,
    pub limit_approved_at: Option<String>,
    /// A stop invalidates commands spawned before the next resume.
    #[serde(skip)]
    pub(crate) generation: i64,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Assignment {
    pub master: i64,
    pub label: String,
    pub request: String,
    pub config: String,
}

#[derive(Debug)]
pub struct MasterMember {
    pub master: i64,
    pub label: String,
    pub job: String,
    pub stopped: bool,
}

pub(super) fn master<R: Row>(row: &R) -> Result<Master, R::Error> {
    Ok(Master {
        id: row.column("id")?,
        request: row.column("request")?,
        config: row.column("config")?,
        root: row.column("root")?,
        stopped: row.column("stopped")?,
        generation: row.column("generation")?,
        job_limit: row.column("job_limit")?,
        limit_approved_at: row.column("limit_approved_at")?,
    })
}

pub(super) fn assignment<R: Row>(row: &R) -> Result<(String, Assignment), R::Error> {
    Ok((
        row.column("job")?,
        Assignment {
            master: row.column("master")?,
            label: row.column("label")?,
            request: row.column("request")?,
            config: row.column("config")?,
        },
    ))
}

pub(super) fn member<R: Row>(row: &R) -> Result<MasterMember, R::Error> {
    Ok(MasterMember {
        master: row.column("master")?,
        job: row.column("job")?,
        label: row.column("label")?,
        stopped: row.column("stopped")?,
    })
}

impl super::Store {
    /// Claims a job number and its assignment together.
    ///
    /// # Errors
    /// Refuses a held master or reports a store failure.
    pub fn assign_job(
        &self,
        id: &str,
        dir: &str,
        assignment: &Assignment,
    ) -> Result<bool, crate::error::Error> {
        let group = self
            .master(assignment.master)?
            .ok_or_else(|| stopped(assignment.master))?;
        self.assign_job_if_current(id, dir, assignment, &group)
    }

    /// Claim the job only if no stop has invalidated the original request.
    ///
    /// # Errors
    /// Refuses a held or stale master or reports a store failure.
    pub fn assign_job_if_current(
        &self,
        id: &str,
        dir: &str,
        assignment: &Assignment,
        group: &Master,
    ) -> Result<bool, crate::error::Error> {
        if group.id != assignment.master || group.stopped {
            return Err(stopped(assignment.master));
        }
        match &self.backend {
            super::Backend::Sqlite(db) => db.assign_job(id, dir, assignment, group.generation),
            super::Backend::Postgres(db) => db.assign_job(id, dir, assignment, group.generation),
        }
    }
}

pub(super) fn stopped(master: i64) -> crate::error::Error {
    crate::error::Error::CheckRefused {
        reason: format!(
            "master {master} has stopped or its hold changed. Inspect it with `super-code master status {master}`"
        ),
    }
}

pub(super) fn check_stop(id: i64, changed: bool) -> Result<(), crate::error::Error> {
    if changed {
        return Ok(());
    }
    Err(crate::error::Error::CheckRefused {
        reason: format!(
            "master {id} is still stopping or its hold changed. Inspect `super-code master status {id}` before trying again"
        ),
    })
}

impl Master {
    pub(crate) const DEFAULT_JOB_LIMIT: i64 = 3;
}

impl super::Store {
    /// Only the interactive master can attest to the person's approval.
    /// A change never kills active jobs or changes another master's setting.
    pub(crate) fn set_job_limit(
        &self,
        group: &Master,
        limit: i64,
        approved: bool,
    ) -> Result<(), crate::error::Error> {
        let raised = limit > Master::DEFAULT_JOB_LIMIT;
        if raised && !approved {
            return Err(crate::error::Error::CheckRefused {
                reason: format!(
                    "ask the user to approve {limit} concurrent jobs for master {}. Use --user-approved only after they agree",
                    group.id
                ),
            });
        }
        let at = raised.then(super::now_utc);
        let changed = match &self.backend {
            super::Backend::Sqlite(db) => db.set_job_limit(group, limit, at.as_deref()),
            super::Backend::Postgres(db) => db.set_job_limit(group, limit, at.as_deref()),
        }?;
        if changed {
            Ok(())
        } else {
            Err(crate::error::Error::CheckRefused {
                reason: format!(
                    "master {} changed. Inspect its current limit before retrying",
                    group.id
                ),
            })
        }
    }

    /// Check before preparing a launch. The store checks again under the
    /// registration lock to cover concurrent starts from other sessions.
    pub(crate) fn require_job_slot(&self, job: &str) -> Result<(), crate::error::Error> {
        match &self.backend {
            super::Backend::Sqlite(db) => db.require_slot(job, None),
            super::Backend::Postgres(db) => db.require_slot(job),
        }
    }
}

/// One other assignment under the same master. A single row covers both a
/// lead and all its workers, even when the lead has already exited.
pub(super) struct Sibling {
    master: i64,
    limit: i64,
    folder: String,
    live: bool,
}

impl Sibling {
    pub(super) fn read<R: Row>(row: &R) -> Result<Self, R::Error> {
        Ok(Self {
            master: row.column("master")?,
            limit: row.column("job_limit")?,
            folder: row.column("dir")?,
            live: row.column("live")?,
        })
    }

    /// A foreground command can be checking the work between vendor turns.
    /// Its existing folder lock reserves that job until the last process exits.
    pub(super) fn require_slot(others: &[Self]) -> Result<(), crate::error::Error> {
        let mut active = 0;
        for job in others {
            let folder = std::path::Path::new(&job.folder);
            if job.live || (folder.is_dir() && super::place::try_lock_folder(folder)?.is_none()) {
                active += 1;
            }
            if active >= job.limit {
                return Err(crate::error::Error::MasterLimit {
                    master: job.master,
                    limit: job.limit,
                });
            }
        }
        Ok(())
    }
}
