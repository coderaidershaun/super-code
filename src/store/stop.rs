//! Provides stop decisions across both stores, to support safe cancellation
//! so that every run of a job observes the same request.

use serde_json::Value;

use super::{Backend, NewCheck, PacketRecord, Store};
use crate::error::Error;
use crate::vendors::Interruption;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RunStop {
    Request,
    Blocked,
    Master,
    OldLaunch,
    Cleanup,
}

impl RunStop {
    /// Only the blocked packet gets time to report the unmet requirement.
    /// A master pause reaches that packet immediately as well.
    pub(super) fn from_status(
        job: &str,
        packet: Option<&str>,
        master_paused: bool,
        grace_expired: Option<bool>,
    ) -> Option<Self> {
        match packet {
            Some("stopped") => Some(Self::Request),
            _ if master_paused => Some(Self::Master),
            Some("blocked") => grace_expired.unwrap_or(true).then_some(Self::Blocked),
            _ if job == "stopped" => Some(Self::Request),
            _ => None,
        }
    }

    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::Request => "its request was stopped",
            Self::Blocked => "a must of its packet is blocked",
            Self::Master => "the master paused this job",
            Self::OldLaunch => {
                "this launch predates a master stop. Inspect the job before starting a new turn"
            }
            Self::Cleanup => "the clean-up orchestrator ended",
        }
    }

    pub(super) fn refusal(self, job: &str) -> Error {
        Error::Job {
            job: job.to_owned(),
            problem: self.reason().to_owned(),
        }
    }
}

pub(super) fn pausing(run: i64) -> Error {
    Error::CheckRefused {
        reason: format!("run {run} is paused and cannot start more agents"),
    }
}

impl Store {
    pub(crate) fn require_unpaused(&self, parent: i64) -> Result<(), Error> {
        if self.requested_pause(parent)?.is_some() {
            return Err(pausing(parent));
        }
        Ok(())
    }

    /// Another recorder can lose database access while this connection
    /// remains healthy. Import its pending halt before allowing another turn.
    ///
    /// # Errors
    /// Returns the recovery note or store error, keeping uncommitted notes.
    pub fn open_halt(&self) -> Result<Option<super::OpenHalt>, Error> {
        super::lost::record_lost_runs(self)?;
        match &self.backend {
            Backend::Sqlite(db) => db.open_halt(),
            Backend::Postgres(db) => db.open_halt(),
        }
    }

    pub(crate) fn request_pause(&self, run: i64, reason: Interruption) -> Result<(), Error> {
        let recorded = match &self.backend {
            Backend::Sqlite(db) => db.request_pause(run, reason.as_str()),
            Backend::Postgres(db) => db.request_pause(run, reason.as_str()),
        }?;
        if recorded {
            return Ok(());
        }
        Err(Error::CheckRefused {
            reason: format!("run {run} already ended or reported a different interruption"),
        })
    }

    pub(crate) fn requested_pause(&self, run: i64) -> Result<Option<Interruption>, Error> {
        let reason = match &self.backend {
            Backend::Sqlite(db) => db.requested_pause(run),
            Backend::Postgres(db) => db.requested_pause(run),
        }?;
        Ok(reason.as_deref().and_then(Interruption::from_stored))
    }

    /// A skill lookup can fail before a run has registered. Check its
    /// generation and raise the halt together so a stop cannot slip between.
    pub(crate) fn halt_launch(
        &self,
        job: &str,
        generation: i64,
        code: &str,
        message: &str,
        run: Option<i64>,
    ) -> Result<(), Error> {
        let raised = match &self.backend {
            Backend::Sqlite(db) => db.halt_launch(job, generation, code, message, run),
            Backend::Postgres(db) => db.halt_launch(job, generation, code, message, run),
        }?;
        if !raised {
            return Err(RunStop::OldLaunch.refusal(job));
        }
        Ok(())
    }

    /// Tell a particular recorder to stop. The PID is never a destination.
    pub(crate) fn stop_worker(&self, job: &str, run: i64) -> Result<(), Error> {
        match &self.backend {
            Backend::Sqlite(db) => db.stop_worker(job, run),
            Backend::Postgres(db) => db.stop_worker(job, run),
        }
    }

    /// Publish the reason and close all open packets in one transaction.
    /// Repeating a stop after lost output preserves the first reason.
    pub(crate) fn stop_job(&self, job: &str, reason: &Value) -> Result<(), Error> {
        self.stop(job, Some(reason), None)
    }

    /// Commit evidence with the packet transition. Only a request-wide
    /// block publishes a job reason and stops the other open packets.
    pub(crate) fn block_packet(
        &self,
        packet: &PacketRecord,
        check: &NewCheck<'_>,
        request: Option<&Value>,
    ) -> Result<(), Error> {
        self.stop(&packet.job, request, Some((packet, check)))
    }

    fn stop(
        &self,
        job: &str,
        request: Option<&Value>,
        blocked: Option<(&PacketRecord, &NewCheck<'_>)>,
    ) -> Result<(), Error> {
        let stopped = match &self.backend {
            Backend::Sqlite(db) => db.stop(job, request, blocked),
            Backend::Postgres(db) => db.stop(job, request, blocked),
        }?;
        if stopped {
            return Ok(());
        }
        if let Some((packet, _)) = blocked {
            return Err(packet.changed());
        }
        let problem = match self.job(job)? {
            None => "no such job",
            Some(_) => {
                "the job has already passed validation or ended. No orchestrators remain to stop"
            }
        };
        Err(Error::Job {
            job: job.to_owned(),
            problem: problem.to_owned(),
        })
    }

    /// Read the master, job and packet in one snapshot on each recorder poll.
    pub(crate) fn run_stop(
        &self,
        job: &str,
        packet: Option<&str>,
        grace_s: u64,
        run: Option<i64>,
    ) -> Result<Option<RunStop>, Error> {
        match &self.backend {
            Backend::Sqlite(db) => db.run_stop(job, packet, grace_s, run),
            Backend::Postgres(db) => db.run_stop(job, packet, grace_s, run),
        }
    }

    /// Why the packet whose folder is `dir` must stop, if it must.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn packet_stop(&self, dir: &str, grace_s: u64) -> Result<Option<String>, Error> {
        let Some(packet) = self.packet_by_dir(dir)? else {
            return Ok(None);
        };
        Ok(self
            .run_stop(&packet.job, Some(&packet.id), grace_s, None)?
            .map(|reason| reason.reason().to_owned()))
    }
}
