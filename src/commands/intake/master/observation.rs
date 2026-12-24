//! Provides the observed state of a job, to support watch and recovery
//! so that both report the same result before a waiter commits it.

use super::stage::{Stage, has_retry, planner_stage, planning_interruption};
use super::{Presence, check_packets};
use crate::commands::decision::step;
use crate::commands::packets::{all_finished, clean, settled_status};
use crate::commands::run::{CLEAN_ORCHESTRATION, MEND, PLAN, RESOLVE, packet_work, step_work};
use crate::store::{CleanStep, Downtime, JobRecord, PacketRecord, Recovery, Session};
use crate::vendors::Interruption;
use serde::Serialize;

/// All three stages can use the same restart command. Only a prepared
/// result awaiting a person's decision may advance to `packets finish`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::commands) enum Workflow {
    Clean,
    Review,
    Deliver,
}

impl Workflow {
    pub(in crate::commands) fn as_str(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::Review => "review",
            Self::Deliver => "deliver",
        }
    }
}

#[derive(Debug, Default, Serialize)]
pub(in crate::commands) struct Handoff {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(in crate::commands) workflow: Option<Workflow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(in crate::commands) review: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(in crate::commands) review_run: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(in crate::commands) delivery_error: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(in crate::commands) local_only: bool,
}

impl Handoff {
    fn read(job: &JobRecord, steps: &[CleanStep], unapplied: bool) -> Self {
        let find = |name| steps.iter().find(|step| step.step == name);
        let ended = find("orchestrate").is_some_and(|s| s.status == "ended");
        let prepared = find("prepare");
        let local_only = prepared.is_some_and(|s| s.status == "prepared_local");
        let review_run =
            clean::inspection(steps, "review").and_then(|step| step.runs.last().copied());
        let review = Observation::outcomes(steps)
            .find(|(title, _)| *title == "review")
            .map(|(_, status)| status.to_owned());
        let workflow = match job.status.as_str() {
            "finished" if unapplied => Some(Workflow::Deliver),
            "awaiting_delivery" => Some(Workflow::Deliver),
            "cleaning" if ended || prepared.is_some() || find("apply").is_some() => {
                Some(Workflow::Deliver)
            }
            // A critic's accepted result can arrive a moment before its
            // owner exits. Keep progress at delivery during that handoff.
            "cleaning"
                if review_run.is_some()
                    && matches!(review.as_deref(), Some("done" | "nothing")) =>
            {
                Some(Workflow::Deliver)
            }
            "cleaning" if review_run.is_some() => Some(Workflow::Review),
            "verified" | "cleaning" => Some(Workflow::Clean),
            _ => None,
        };
        // Older stores did not record preparation errors. Absence of a
        // prepared result alone cannot distinguish a crash from a refusal.
        let delivery_error = find("prepare-error")
            .filter(|step| job.status == "cleaning" && step.status == "failed")
            .map(|step| step.detail.clone());
        Self {
            workflow,
            review: if workflow == Some(Workflow::Review) {
                None
            } else {
                review.or_else(|| ended.then(|| "unrecorded".to_owned()))
            },
            review_run,
            delivery_error,
            local_only,
        }
    }

    fn status(&self, sessions: &[Session], history: &Recovery) -> &'static str {
        let running = || {
            sessions
                .iter()
                .filter(|s| s.status == "running" && s.interruption.is_none())
        };
        let reviewer = self.review_run.map(|run| history.current(run));
        match self.workflow {
            Some(Workflow::Deliver) if running().any(|s| s.step.as_deref() == Some(RESOLVE)) => {
                "delivering"
            }
            Some(Workflow::Deliver) if self.delivery_error.is_some() => "delivery_failed",
            Some(Workflow::Deliver) => "delivery_pending",
            Some(Workflow::Review) if running().any(|s| Some(s.run) == reviewer) => "reviewing",
            Some(Workflow::Review) => "review_pending",
            _ if running().any(|s| s.purpose == CLEAN_ORCHESTRATION) => "cleaning",
            _ => "clean_pending",
        }
    }

    pub(in crate::commands) fn next(job: &JobRecord) -> String {
        let id = &job.id;
        if job.status == "awaiting_delivery" {
            format!("super-code packets finish {id} <choice>")
        } else {
            format!("super-code clean {id}")
        }
    }
}

#[derive(Debug)]
pub(in crate::commands) struct Observation {
    pub(in crate::commands) packets: Vec<PacketRecord>,
    pub(in crate::commands) steps: Vec<CleanStep>,
    pub(in crate::commands) status: String,
    pub(in crate::commands) handoff: Handoff,
    pub(in crate::commands) history: Recovery,
    pub(in crate::commands) interruption: Option<(i64, Interruption)>,
}

impl Observation {
    /// A new assignment supersedes the old verdict. Explicit shortfalls
    /// and legacy outcomes without an assignment remain on the record.
    pub(in crate::commands) fn outcomes(steps: &[CleanStep]) -> impl Iterator<Item = (&str, &str)> {
        steps.iter().filter_map(move |step| {
            let title = step.step.strip_prefix("concern:")?;
            if step.status != "not-done"
                && let Some(latest) = clean::inspection(steps, title)
                && (latest.runs != step.runs
                    || (title == "review" && !clean::current_review(steps)))
            {
                return None;
            }
            Some((title, step.status.as_str()))
        })
    }

    pub(in crate::commands) fn new(
        packets: Vec<PacketRecord>,
        steps: Vec<CleanStep>,
        sessions: &[Session],
    ) -> Self {
        Self {
            packets,
            steps,
            status: String::new(),
            handoff: Handoff::default(),
            history: Recovery::from_sessions(sessions),
            interruption: None,
        }
    }

    pub(in crate::commands) fn downtime(&self) -> Option<&Downtime> {
        let (run, _) = self.interruption?;
        self.history.pauses.get(&run)
    }

    pub(super) fn unapplied(&self) -> bool {
        self.steps
            .iter()
            .any(|s| s.step == "apply" && s.status == "not_applied")
    }

    pub(in crate::commands) fn project(
        &mut self,
        job: &JobRecord,
        sessions: &[Session],
        presence: Presence<'_>,
    ) {
        self.status.clone_from(&job.status);
        let phase = job.status.as_str();
        let unapplied = self.unapplied();
        self.handoff = Handoff::read(job, &self.steps, unapplied);
        if phase == "cleaning" {
            self.status = self.handoff.status(sessions, &self.history).into();
        }
        let planning = phase == "written" && presence.master.is_some();
        if check_packets(phase) && (phase != "merged" || !all_finished(&self.packets)) {
            let building = presence
                .live
                .is_some_and(|live| live.building(&self.packets));
            self.observe_build(sessions, building);
        } else if presence.check_turn(phase) {
            self.observe_turns(job, sessions, planning);
        } else if planning {
            self.status = "planning".into();
        }
        if presence.check_lead(phase) {
            self.observe_lead(sessions, presence.live.is_some());
        }
        let current = match presence.unavailable(job, &self.packets, unapplied) {
            Some(Stage::Stopping) => "stopping",
            Some(Stage::Stopped) => "stopped",
            Some(Stage::Orphaned) => "orphaned",
            Some(Stage::Busy) => "busy",
            Some(Stage::WrappingUp) => "wrapping_up",
            Some(Stage::Pausing) => "pausing",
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
        if live
            || matches!(
                self.status.as_str(),
                "blocked" | "failed" | "paused" | "delivery_failed"
            )
        {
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
        // Follow the current step through every continuation.
        // An interrupted initial prompt fit falls back to the original request.
        let turn = sessions.iter().rev().find(|s| match job.status.as_str() {
            "written" => s.packet.is_none() && s.step.as_deref() != Some(step::FIT_REQUEST),
            "merged" => s.step.as_deref() == Some(MEND),
            "verified" => s.step.as_deref() == Some("git-commit"),
            "cleaning"
                if self
                    .steps
                    .iter()
                    .any(|step| step.step == "orchestrate" && step.status == "ended") =>
            {
                s.step.as_deref() == Some(RESOLVE)
            }
            "cleaning" => s.purpose == CLEAN_ORCHESTRATION,
            _ => false,
        });
        let Some(turn) = turn else { return };
        if let Some(run) = step_work(sessions, turn.run).interruption()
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
            if packet.status == "paused"
                && let Some(run) = packet_work(sessions, &packet.id).interruption()
                && let Some(reason) = run.interruption
                && self.interruption.is_none_or(|(id, _)| run.run > id)
            {
                self.interruption = Some((run.run, reason));
            }
        }
        let any = |state| self.packets.iter().any(|p| p.status == state);
        self.status = if building {
            "running"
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
        } else if has_retry(&self.packets, sessions) {
            "failed"
        } else if all_finished(&self.packets) {
            "ended"
        } else if any("blocked") || any("failed") || any("unfinished") {
            "blocked"
        } else {
            "paused"
        }
        .into();
    }
}
