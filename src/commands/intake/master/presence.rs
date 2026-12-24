//! Provides a shared view of running agents and folder ownership, to support
//! stop and restart decisions so that watch and the master agree on idle jobs.

use std::path::Path;

use super::stage::Stage;
use crate::commands::run::is_lead;
use crate::error::Error;
use crate::store::{JobRecord, Session, place};

/// A live packet and its lead may outlast each other. A lost recorder
/// keeps its worktree reserved while a vendor or tool still runs there.
#[derive(Debug, Default, Clone, Copy)]
pub(in crate::commands) struct LiveJob {
    pub(in crate::commands) lead: Option<i64>,
    pub(in crate::commands) packets: bool,
    pub(in crate::commands) orphaned: bool,
}

impl LiveJob {
    pub(super) fn from_sessions(sessions: &[Session]) -> Option<Self> {
        let mut live = None;
        for run in sessions.iter().filter(|s| s.status == "running") {
            let job = live.get_or_insert_with(Self::default);
            if is_lead(run) {
                job.lead = Some(run.run);
            }
            job.packets |= run.packet.is_some();
            job.orphaned |= !crate::process::alive(run.recorder_pid);
        }
        live
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::commands) enum Folder {
    Available,
    Busy,
    Missing,
}

impl Folder {
    pub(in crate::commands) fn inspect(folder: &Path) -> Result<Self, Error> {
        if !folder.is_dir() {
            return Ok(Self::Missing);
        }
        if place::try_lock_folder(folder)?.is_none() {
            return Ok(Self::Busy);
        }
        Ok(Self::Available)
    }
}

#[derive(Clone, Copy)]
pub(in crate::commands) struct Presence {
    pub(in crate::commands) master: Option<i64>,
    pub(in crate::commands) held: bool,
    pub(in crate::commands) live: Option<LiveJob>,
    pub(in crate::commands) folder: Folder,
}

pub(in crate::commands) fn check_packets(phase: &str) -> bool {
    matches!(phase, "running" | "ended" | "confirmed" | "merged")
}

impl Presence {
    pub(in crate::commands) fn check_turn(self, phase: &str) -> bool {
        self.live.is_none() && matches!(phase, "written" | "merged" | "verified" | "cleaning")
    }

    pub(in crate::commands) fn check_lead(self, phase: &str) -> bool {
        self.master.is_some()
            && self.live.and_then(|live| live.lead).is_none()
            && (check_packets(phase) || matches!(phase, "verified" | "cleaning"))
    }

    /// A job can be busy before its first recorder starts, or while
    /// delivering a previously kept branch after its last recorder ends.
    pub(super) fn unavailable(self, job: &JobRecord, unapplied: bool) -> Option<Stage> {
        let stopping = self.held || job.status == "stopped";
        let busy = self.folder == Folder::Busy;
        let finished =
            matches!(job.status.as_str(), "finished" | "removed" | "applied") && !unapplied;
        if stopping && (self.live.is_some() || busy) {
            return Some(Stage::Stopping);
        }
        if self.live.is_some_and(|live| live.orphaned) {
            return Some(Stage::Orphaned);
        }
        if self.live.is_none() && busy {
            return Some(Stage::Busy);
        }
        if !finished && stopping {
            return Some(Stage::Stopped);
        }
        if !finished && self.live.is_none() && self.folder == Folder::Missing {
            return Some(Stage::Missing);
        }
        None
    }
}
