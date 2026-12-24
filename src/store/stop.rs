//! Provides stop decisions across both stores, to support safe cancellation
//! so that every run of a job observes the same request.

use serde_json::Value;

use super::{Backend, NewCheck, OpenHalt, PacketRecord, Store};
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

impl OpenHalt {
    pub(crate) fn reviewable(&self) -> bool {
        matches!(
            self.code.as_str(),
            "validation-changed" | "packet-missing" | "check-cannot-run" | "prompt-fit-failed"
        )
    }
}

impl Store {
    /// A waiter may only settle the attempt it actually inspected.
    pub(crate) fn transition_packet(
        &self,
        packet: &PacketRecord,
        next: &str,
    ) -> Result<bool, Error> {
        match &self.backend {
            Backend::Sqlite(records) => records.transition_packet(packet, next),
            Backend::Postgres(records) => records.transition_packet(packet, next),
        }
    }

    /// A block can overtake a review without taking the packet's folder
    /// lock. Commit a decision only if the same attempt still owns the work.
    pub(crate) fn save_decision(
        &self,
        packet: &PacketRecord,
        decision: &Value,
    ) -> Result<(), Error> {
        let saved = match &self.backend {
            Backend::Sqlite(db) => db.save_decision(packet, decision),
            Backend::Postgres(db) => db.save_decision(packet, decision),
        }?;
        if !saved {
            return Err(packet.changed());
        }
        Ok(())
    }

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
    pub fn open_halt(&self) -> Result<Option<OpenHalt>, Error> {
        super::lost::record_lost_runs(self)?;
        Ok(self.halts(false)?.into_iter().find(|halt| {
            !self
                .reviewing
                .iter()
                .any(|(id, code)| halt.id == *id && halt.code == *code)
        }))
    }

    // Only this handle observes the exception. Consuming it prevents a failed
    // review from leaving an exception on a handle the caller can reuse.
    pub(crate) fn review_validation_halts<T>(
        mut self,
        selected: &[&OpenHalt],
        review: impl FnOnce(&Self) -> Result<T, Error>,
    ) -> Result<(Self, T), Error> {
        if selected.is_empty() {
            return Err(Error::HaltClear {
                reason: "no halt selected".into(),
            });
        }
        if let Some(other) = selected.iter().find(|halt| !halt.reviewable()) {
            return Err(Error::HaltClear {
                reason: format!("{} requires terminal confirmation", other.code),
            });
        }
        self.reviewing = selected
            .iter()
            .map(|halt| (halt.id, halt.code.clone()))
            .collect();
        let approval = review(&self)?;
        self.reviewing.clear();
        Ok((self, approval))
    }

    /// Clears one halt after terminal confirmation. Returns false if it already closed.
    ///
    /// # Errors
    /// Returns the error of the store if it cannot update the halt.
    pub fn clear_halt(&self, id: i64) -> Result<bool, Error> {
        self.clear_halts(&[id], None)
    }

    // One decision covers this exact set. If another caller cleared even
    // one of them while the reviewer worked, roll back the whole group.
    pub(crate) fn clear_halts(&self, ids: &[i64], review: Option<i64>) -> Result<bool, Error> {
        let note = review
            .map(|run| format!(" [cleared by review run {run}]"))
            .unwrap_or_default();
        match &self.backend {
            Backend::Sqlite(db) => db.clear_halts(ids, &note),
            Backend::Postgres(db) => db.clear_halts(ids, &note),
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
