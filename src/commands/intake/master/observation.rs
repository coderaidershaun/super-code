//! Provides the observed state of a job, to support watch and recovery
//! so that both report the same result before a waiter commits it.

use super::stage::{Stage, planner_stage, planning_interruption};
use super::{Presence, check_packets};
use crate::commands::decision::step;
use crate::commands::packets::{ATTEMPTS, all_finished, attempts, settled_status};
use crate::commands::run::{
    CLEAN_ORCHESTRATION, MEND, PLAN, RESOLVE, attempt, family, interrupted,
};
use crate::store::{CleanStep, JobRecord, PacketRecord, Session};
use crate::vendors::Interruption;

#[derive(Debug)]
pub(in crate::commands) struct Observation {
    pub(in crate::commands) packets: Vec<PacketRecord>,
    pub(in crate::commands) steps: Vec<CleanStep>,
    pub(in crate::commands) status: String,
    pub(in crate::commands) interruption: Option<(i64, Interruption)>,
}

impl Observation {
    pub(super) fn unapplied(&self) -> bool {
        self.steps
            .iter()
            .any(|s| s.step == "apply" && s.status == "not_applied")
    }

    pub(in crate::commands) fn project(
        &mut self,
        job: &JobRecord,
        sessions: &[Session],
        presence: Presence,
    ) {
        let phase = job.status.as_str();
        let planning = phase == "written" && presence.master.is_some();
        if check_packets(phase) && (phase != "merged" || !all_finished(&self.packets)) {
            self.observe_build(sessions, presence.live.is_some_and(|live| live.packets));
        } else if presence.check_turn(phase) {
            self.observe_turns(job, sessions, planning);
        } else if planning {
            self.status = "planning".into();
        }
        if presence.check_lead(phase) {
            self.observe_lead(sessions, presence.live.is_some());
        }
        let unapplied = self.unapplied();
        let current = match presence.unavailable(job, unapplied) {
            Some(Stage::Stopping) => "stopping",
            Some(Stage::Stopped) => "stopped",
            Some(Stage::Orphaned) => "orphaned",
            Some(Stage::Busy) => "busy",
            Some(Stage::Missing) => "missing",
            _ if phase == "finished" && unapplied => "not_applied",
            _ => return,
        };
        self.status = current.into();
    }

    // The stored step name stays "plan" for the lead's whole session. It can
    // disconnect during a build without stopping the workers it started.
    fn observe_lead(&mut self, sessions: &[Session], live: bool) {
        let Some(lead) = sessions
            .iter()
            .rev()
            .find(|s| s.step.as_deref() == Some(PLAN))
        else {
            return;
        };
        if let Some(reason) = lead.interruption
            && self.interruption.is_none_or(|(id, _)| id < lead.run)
        {
            self.interruption = Some((lead.run, reason));
        }
        if live || matches!(self.status.as_str(), "blocked" | "failed" | "paused") {
            return;
        }
        if lead.interruption.is_some() {
            self.status = "paused".into();
        } else if matches!(lead.status.as_str(), "failed" | "killed") {
            self.status = "failed".into();
        }
    }

    fn observe_turns(&mut self, job: &JobRecord, sessions: &[Session], planning: bool) {
        if planning {
            let stage = planner_stage(job, &self.packets, sessions);
            self.status = match stage {
                Stage::Assigned => "assigned",
                Stage::Planning => "planning",
                Stage::Revise => "revise",
                Stage::Review => "review",
                Stage::Paused => "paused",
                _ => "failed",
            }
            .into();
            if stage == Stage::Paused {
                self.interruption =
                    planning_interruption(sessions).and_then(|s| Some((s.run, s.interruption?)));
            }
            return;
        }
        // Only the latest turn of this stage and its children can block it.
        // An interrupted initial prompt fit falls back to the original request.
        let turn = sessions.iter().rev().find(|s| match job.status.as_str() {
            "written" => s.packet.is_none() && s.step.as_deref() != Some(step::FIT_REQUEST),
            "merged" => s.step.as_deref() == Some(MEND),
            "cleaning" => s.purpose == CLEAN_ORCHESTRATION || s.step.as_deref() == Some(RESOLVE),
            _ => false,
        });
        let Some(turn) = turn else { return };
        if let Some(run) = interrupted(&family(sessions, turn.run))
            && let Some(reason) = run.interruption
        {
            self.interruption = Some((run.run, reason));
            self.status = "paused".into();
        } else if matches!(job.status.as_str(), "merged" | "cleaning")
            && matches!(turn.status.as_str(), "failed" | "killed")
        {
            self.status = "failed".into();
        }
    }

    fn observe_build(&mut self, sessions: &[Session], building: bool) {
        for packet in &mut self.packets {
            if let Some(status) = settled_status(packet, sessions) {
                packet.status = status.to_owned();
            }
            // A worker from a previous attempt cannot pause the current owner.
            if packet.status == "paused"
                && let Some(owner) = packet.run_id
                && let Some(run) = interrupted(&attempt(sessions, &packet.id, owner))
                && let Some(reason) = run.interruption
                && self.interruption.is_none_or(|(id, _)| run.run > id)
            {
                self.interruption = Some((run.run, reason));
            }
        }
        let any = |state| self.packets.iter().any(|p| p.status == state);
        self.status = if building {
            "running"
        } else if any("blocked")
            || self.packets.iter().any(|p| {
                matches!(p.status.as_str(), "failed" | "unfinished")
                    && attempts(sessions, p) >= ATTEMPTS
            })
        {
            "blocked"
        } else if any("written") {
            "review"
        } else if any("confirmed") {
            if self.status == "confirmed" && self.packets.iter().all(|p| p.run_id.is_none()) {
                "confirmed"
            } else {
                "partial"
            }
        } else if any("paused") {
            "paused"
        } else if any("failed") || any("unfinished") {
            "failed"
        } else if all_finished(&self.packets) {
            "ended"
        } else {
            "paused"
        }
        .into();
    }
}
