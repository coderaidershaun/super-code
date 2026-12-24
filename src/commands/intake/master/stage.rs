//! Provides the next safe action for a saved job, to support fresh sessions
//! so that a completed vendor turn alone never counts as a passed check.

use std::path::Path;

use super::{Folder, Presence};
use crate::commands::{decision::step, packets, run::PLAN};
use crate::packets::{BRIEF_FILE, ORCHESTRATORS_FILE, git, labels_of};
use crate::store::{JobRecord, PacketRecord, Session};
use serde::Serialize;

#[derive(Debug, Serialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(in crate::commands) enum Stage {
    Missing,
    Stopping,
    Stopped,
    Orphaned,
    Busy,
    Assigned,
    Planning,
    Supervising,
    Brief,
    Split,
    New,
    Author,
    Revise,
    Review,
    Confirmed,
    Partial,
    Building,
    WrappingUp,
    Pausing,
    Collect,
    Paused,
    Failed,
    Blocked,
    Merge,
    Conflict,
    Verify,
    Clean,
    Deliver,
    Finished,
    Removed,
}

impl Stage {
    pub(super) fn needs_slot(self) -> bool {
        matches!(
            self,
            Self::Assigned
                | Self::Review
                | Self::Revise
                | Self::Paused
                | Self::Failed
                | Self::Confirmed
                | Self::Partial
                | Self::Merge
                | Self::Conflict
                | Self::Verify
                | Self::Clean
                | Self::Deliver
        )
    }
}

pub(super) struct Evidence<'a> {
    pub(super) presence: Presence<'a>,
    pub(super) job: &'a JobRecord,
    pub(super) packets: &'a [PacketRecord],
    pub(super) sessions: &'a [Session],
    pub(super) unapplied: bool,
    pub(super) validated: bool,
}

/// An exhausted or independently blocked packet does not use up another
/// packet's retry. Paused turns are continuations and need no retry at all.
pub(super) fn has_retry(packets: &[PacketRecord], sessions: &[Session]) -> bool {
    packets.iter().any(|packet| {
        matches!(packet.status.as_str(), "failed" | "unfinished")
            && packets::attempts(sessions, packet) < packets::ATTEMPTS
    })
}

/// Both dispatch and status must agree when no packet can progress.
pub(super) fn remaining_work(
    status: &str,
    packets: &[PacketRecord],
    sessions: &[Session],
) -> Option<Stage> {
    if packets.is_empty() {
        return Some(Stage::Missing);
    }
    if packets.iter().any(|packet| packet.status == "written") {
        return Some(Stage::Review);
    }
    if packets.iter().any(|packet| packet.status == "confirmed") {
        return Some(
            if status == "running" || packets.iter().any(|p| p.run_id.is_some()) {
                Stage::Partial
            } else {
                Stage::Confirmed
            },
        );
    }
    // Wait commits the projected outcome before a retry or merge.
    if status == "running" || packets.iter().any(|p| p.status == "running") {
        return Some(Stage::Collect);
    }
    if packets.iter().any(|p| p.status == "paused") {
        return Some(Stage::Paused);
    }
    if has_retry(packets, sessions) {
        return Some(Stage::Failed);
    }
    if !packets::all_finished(packets) {
        return Some(Stage::Blocked);
    }
    None
}

/// A lead can report a failed decision and exit successfully. A new
/// decision supersedes the failure, as does a replacement lead.
pub(super) fn planning_interruption(sessions: &[Session]) -> Option<&Session> {
    let lead = sessions
        .iter()
        .rev()
        .find(|s| s.step.as_deref() == Some(PLAN))?;
    if lead.interruption.is_some() {
        return Some(lead);
    }
    sessions
        .iter()
        .rev()
        .take_while(|run| run.run > lead.run)
        .find(|run| {
            matches!(
                run.step.as_deref(),
                Some(step::FIT_JOB | step::COUNT_ORCHESTRATORS)
            )
        })
        .filter(|run| run.interruption.is_some())
}

pub(super) fn planner_stage(
    job: &JobRecord,
    packets: &[PacketRecord],
    sessions: &[Session],
) -> Stage {
    let revising = super::revisions::outstanding(Path::new(&job.dir));
    let Some(planner) = sessions
        .iter()
        .rev()
        .find(|s| s.step.as_deref() == Some(PLAN))
    else {
        return if revising {
            Stage::Revise
        } else {
            Stage::Assigned
        };
    };
    if planner.status == "running" {
        return Stage::Planning;
    }
    if planning_interruption(sessions).is_some() {
        return Stage::Paused;
    }
    if revising {
        return Stage::Revise;
    }
    let list = Path::new(&job.dir).join(ORCHESTRATORS_FILE);
    let planned = std::fs::read_to_string(&list).map_or(0, |text| labels_of(&text).len());
    if planner.status != "completed"
        || planned == 0
        || packets.len() != planned
        || packets.iter().any(|p| {
            !Path::new(&p.dir)
                .join(crate::packets::FITTED_FILE)
                .is_file()
        })
    {
        return Stage::Failed;
    }
    Stage::Review
}

impl Evidence<'_> {
    pub(super) fn stage(&self) -> Stage {
        let status = self.job.status.as_str();
        if let Some(stage) = self
            .presence
            .unavailable(self.job, self.packets, self.unapplied)
        {
            return stage;
        }
        if let Some(live) = self.presence.live {
            return match status {
                "written" => Stage::Planning,
                _ if live.building(self.packets) => Stage::Building,
                _ if live.lead.is_some() => Stage::Supervising,
                _ => Stage::Busy,
            };
        }
        if matches!(status, "finished" | "applied") && !self.unapplied {
            return Stage::Finished;
        }
        if status == "removed" {
            return Stage::Removed;
        }
        if status == "awaiting_delivery" {
            return Stage::Deliver;
        }
        if self.validated || matches!(status, "verified" | "cleaning") || self.unapplied {
            return Stage::Clean;
        }
        // A partial merge leaves unfinished owners outside the merged tree.
        if status == "merged" && packets::all_finished(self.packets) {
            return Stage::Verify;
        }
        if status == "written" {
            return self.planning();
        }
        self.packet_stage(status)
    }

    fn packet_stage(&self, status: &str) -> Stage {
        if let Some(stage) = remaining_work(status, self.packets, self.sessions) {
            return stage;
        }
        let Some(root) = Path::new(&self.job.dir).ancestors().nth(3) else {
            return Stage::Missing;
        };
        if let Ok(top) = git::top(root) {
            let merged = git::trees_root(&top).join(&self.job.id).join("merged");
            if merged.exists()
                && git::git(&merged, &["rev-parse", "-q", "--verify", "MERGE_HEAD"]).is_ok()
            {
                return Stage::Conflict;
            }
        }
        Stage::Merge
    }

    fn planning(&self) -> Stage {
        if self.presence.master.is_some() {
            return planner_stage(self.job, self.packets, self.sessions);
        }
        let folder = Path::new(&self.job.dir);
        let list = folder.join(ORCHESTRATORS_FILE);
        let planned = std::fs::read_to_string(&list).map_or(0, |text| labels_of(&text).len());
        if !folder.join(BRIEF_FILE).is_file() {
            return Stage::Brief;
        }
        if planned == 0 {
            return Stage::Split;
        }
        if self.packets.len() < planned {
            return Stage::New;
        }
        if self.packets.iter().any(|p| {
            std::fs::read_to_string(Path::new(&p.dir).join(crate::packets::JOB_FILE))
                .is_ok_and(|text| text.trim().is_empty())
        }) {
            return Stage::Author;
        }
        Stage::Review
    }

    pub(super) fn supervise(&self, stage: Stage, lead: Option<i64>) -> Option<String> {
        let master = self.presence.master?;
        if self.presence.live.is_some()
            || self.presence.held
            || self.presence.folder != Folder::Available
            || !super::can_supervise(&self.job.status)
            || (lead.is_none() && stage != Stage::Revise)
            || matches!(
                stage,
                Stage::Blocked | Stage::Review | Stage::Conflict | Stage::Missing
            )
        {
            return None;
        }
        Some(format!(
            "super-code master launch {master} --retry {}",
            self.job.id
        ))
    }

    pub(super) fn next(&self, stage: Stage) -> Option<String> {
        let job = &self.job.id;
        let master = self.presence.master;
        let command = match stage {
            Stage::Assigned => format!("master launch {}", master?),
            Stage::Planning
            | Stage::Supervising
            | Stage::Building
            | Stage::WrappingUp
            | Stage::Pausing
            | Stage::Busy
                if master.is_some() =>
            {
                format!("master wait {} --job {job}", master?)
            }
            Stage::Planning
            | Stage::Supervising
            | Stage::WrappingUp
            | Stage::Pausing
            | Stage::Busy
            | Stage::Orphaned
            | Stage::Stopping => format!("sessions {job}"),
            Stage::Brief | Stage::Author => return None,
            Stage::Split => format!("orchestrators --brief-file .super-code/jobs/{job}/brief.md"),
            Stage::New => format!("packets new {job}"),
            Stage::Review => format!("packets ready {job}"),
            Stage::Confirmed | Stage::Partial => format!("packets start {job}"),
            Stage::Building | Stage::Collect => format!("packets wait {job} --timeout 30"),
            Stage::Revise | Stage::Paused | Stage::Failed if self.job.status == "written" => {
                format!("master launch {} --retry {job}", master?)
            }
            Stage::Revise | Stage::Paused | Stage::Failed => format!("packets start {job}"),
            Stage::Merge => format!("packets merge {job}"),
            Stage::Conflict => format!("packets merge {job} --continue"),
            Stage::Verify => format!("packets verify {job}"),
            Stage::Clean => format!("clean {job}"),
            Stage::Deliver => format!("packets finish {job} <choice>"),
            Stage::Stopped | Stage::Blocked | Stage::Finished | Stage::Missing | Stage::Removed => {
                return None;
            }
        };
        Some(format!("super-code {command}"))
    }
}
