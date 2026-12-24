//! Provides a shared view of running agents and folder ownership, to support
//! stop and restart decisions so that watch and the master agree on idle jobs.

use std::collections::HashSet;
use std::path::Path;

use super::stage::Stage;
use crate::commands::packets::finished;
use crate::commands::run::is_lead;
use crate::error::Error;
use crate::store::{JobRecord, PacketRecord, Session, place};

/// A live packet and its lead may outlast each other. A lost recorder
/// keeps its worktree reserved while a vendor or tool still runs there.
#[derive(Debug, Default)]
pub(in crate::commands) struct LiveJob {
    pub(in crate::commands) lead: Option<i64>,
    packet_ids: HashSet<String>,
    helper: bool,
    unpaused: bool,
    pub(in crate::commands) orphaned: bool,
}

impl LiveJob {
    pub(in crate::commands) fn from_sessions(sessions: &[Session]) -> Option<Self> {
        let mut live = None;
        for run in sessions.iter().filter(|s| s.status == "running") {
            let job = live.get_or_insert_with(Self::default);
            job.track(
                is_lead(run).then_some(run.run),
                run.packet.as_deref(),
                run.interruption,
            );
            job.orphaned |= !crate::process::alive(run.recorder_pid);
        }
        live
    }

    pub(in crate::commands) fn track(
        &mut self,
        lead: Option<i64>,
        packet: Option<&str>,
        interruption: Option<crate::vendors::Interruption>,
    ) {
        self.unpaused |= interruption.is_none();
        if let Some(id) = packet {
            self.packet_ids.insert(id.to_owned());
        } else if lead.is_some() {
            self.lead = lead;
        } else {
            self.helper = true;
        }
    }

    pub(in crate::commands) fn has_packets(&self) -> bool {
        !self.packet_ids.is_empty()
    }

    /// Delivery can finish before the lead exits. The same is true for a
    /// packet owner after acceptance. An independent helper may still be working.
    pub(in crate::commands) fn wrapping_up(&self, phase: &str, packets: &[PacketRecord]) -> bool {
        let accepted = check_packets(phase) && self.has_packets() && !self.building(packets);
        self.unpaused
            && !self.orphaned
            && (matches!(phase, "finished" | "removed" | "applied")
                || (!self.helper && (phase == "awaiting_delivery" || accepted)))
    }

    pub(super) fn building(&self, packets: &[PacketRecord]) -> bool {
        self.packet_ids.iter().any(|id| {
            !packets
                .iter()
                .any(|packet| packet.id == *id && finished(&packet.status))
        })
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
pub(in crate::commands) struct Presence<'a> {
    pub(in crate::commands) master: Option<i64>,
    pub(in crate::commands) held: bool,
    pub(in crate::commands) live: Option<&'a LiveJob>,
    pub(in crate::commands) folder: Folder,
}

pub(in crate::commands) fn check_packets(phase: &str) -> bool {
    matches!(phase, "running" | "ended" | "confirmed" | "merged")
}

impl Presence<'_> {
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
    pub(super) fn unavailable(
        self,
        job: &JobRecord,
        packets: &[PacketRecord],
        unapplied: bool,
    ) -> Option<Stage> {
        let stopping = self.held || job.status == "stopped";
        let busy = self.folder == Folder::Busy;
        let finished = matches!(job.status.as_str(), "removed" | "applied")
            || (job.status == "finished" && !unapplied);
        if stopping && (self.live.is_some() || busy) {
            return Some(Stage::Stopping);
        }
        if self.live.is_some_and(|live| live.orphaned) {
            return Some(Stage::Orphaned);
        }
        if let Some(live) = self.live {
            if !live.unpaused {
                return Some(Stage::Pausing);
            }
            if !unapplied && live.wrapping_up(&job.status, packets) {
                return Some(Stage::WrappingUp);
            }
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
