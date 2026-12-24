//! Provides the activity shared by both watch views, to support interrupted jobs
//! so that progress stays accurate even when no lead is waiting for the result.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use crate::commands::decision::step;
use crate::commands::master::{Folder, Handoff, LiveJob, Observation, Presence, check_packets};
use crate::commands::run::{PLAN, packet_work};
use crate::error::Error;
use crate::store::{JobRecord, MasterMember, Recovery, RunRecord, Store, watch::Update};
use crate::vendors::Interruption;

#[derive(Debug, Default)]
pub(super) struct Activity {
    pub(super) recovery: Recovery,
    pub(super) empty_masters: BTreeMap<i64, bool>,
    pub(super) job_limits: HashMap<i64, i64>,
    pub(super) members: HashMap<String, MasterMember>,
    pub(super) unread: HashMap<String, i64>,
    pub(super) missing_recorders: HashSet<i64>,
    pub(super) reports: HashMap<i64, Report>,
    pub(super) retries: HashMap<i64, i64>,
    pending: HashSet<i64>,
    live_jobs: HashMap<String, LiveJob>,
    live_runs: HashSet<i64>,
}

#[derive(Debug)]
pub(super) struct Message {
    pub at: String,
    pub text: String,
}

/// The most recent event and up to three distinct assistant messages, newest first.
#[derive(Debug, Default)]
pub(super) struct Report {
    pub kind: String,
    pub at: String,
    pub tool: Option<String>,
    pub messages: Vec<Message>,
    tool_id: Option<String>,
}

impl Report {
    pub(super) fn include(&mut self, update: Update) {
        if self.kind.is_empty() {
            self.kind.clone_from(&update.kind);
            self.at.clone_from(&update.at);
            self.tool_id.clone_from(&update.tool_id);
        }
        let Some(text) = update.excerpt else { return };
        if update.kind == "tool_call"
            && self.tool.is_none()
            && (self.kind == "tool_call" || self.tool_id.is_some())
            && self.tool_id == update.tool_id
            && !text.is_empty()
            && text.len() <= 64
            && text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_.:-".contains(c))
        {
            self.tool = Some(text);
        } else if update.kind == "text" && self.messages.len() < 3 {
            let text = report_text(&text);
            if !text.is_empty() && !self.messages.iter().any(|message| message.text == text) {
                self.messages.push(Message {
                    at: update.at,
                    text,
                });
            }
        }
    }

    pub(super) fn description(&self) -> String {
        let tool = self.tool.as_deref().unwrap_or("tool");
        match self.kind.as_str() {
            "tool_call" => format!("Called {tool}"),
            "tool_result" => format!("Result from {tool}"),
            "error" => "Vendor error".into(),
            _ => "Agent report".into(),
        }
    }
}

// Assistant prose may quote commands or credentials. Omit suspect lines and
// keep the transcript intact for a deliberate inspection with show.
pub(super) fn report_text(text: &str) -> String {
    report_lines(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn report_lines(text: &str) -> String {
    let mut prose = Vec::new();
    let mut code = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with("```") {
            code = !code;
            continue;
        }
        if code
            || line.contains(|c: char| {
                (c.is_control() && c != '\t')
                    || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
        {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if line.starts_with(['$', '>'])
            || [
                "api_key",
                "api-key",
                "api key",
                "password",
                "secret",
                "token=",
                "token:",
                "bearer ",
                "authorization:",
                "private key",
                "ghp_",
                "github_pat_",
                "://",
                "curl ",
                "\"prompt\"",
                "\"command\"",
            ]
            .iter()
            .any(|value| lower.contains(value))
        {
            continue;
        }
        if !line.is_empty() && !lower.split_whitespace().any(|word| word.starts_with("sk-")) {
            prose.push(line);
        }
    }
    let mut result = prose.join("\n");
    if let Some((at, _)) = result.char_indices().nth(400) {
        result.truncate(at);
        result.push('…');
    }
    result
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum View {
    Terminal,
    Once,
}

impl Activity {
    pub(super) fn from_runs(runs: &[RunRecord]) -> Self {
        let recovery = Recovery::from_runs(runs);
        let mut retries = HashMap::new();
        let mut plans = HashMap::new();
        // Only one feature split belongs to a job. Prompt checks can be for
        // different workers even when they share a step and parent.
        for run in runs {
            if run.step.as_deref() == Some(step::COUNT_ORCHESTRATORS)
                && let Some(job) = run.job.as_deref()
                && let Some(next) =
                    plans.insert((job, run.parent.map(|id| recovery.agent(id))), run.run)
                && matches!(run.status.as_str(), "failed" | "killed")
                && recovery.current(run.run) == run.run
            {
                retries.insert(run.run, next);
            }
        }
        Self {
            recovery,
            retries,
            ..Self::default()
        }
    }

    pub(super) fn read(store: &Store, runs: &[RunRecord]) -> Result<Self, Error> {
        let mut activity = Self::from_runs(runs);
        for master in store.master_states()? {
            activity.empty_masters.insert(master.id, master.stopped);
            activity.job_limits.insert(master.id, master.job_limit);
        }
        for member in store.master_members()? {
            activity.empty_masters.remove(&member.master);
            activity.members.insert(member.job.clone(), member);
        }
        activity.unread = store.lead_unread_counts()?.into_iter().collect();
        for run in runs.iter().filter(|run| run.status == "running") {
            activity.live_runs.insert(run.run);
            let missing = !crate::process::alive(run.recorder_pid);
            if missing {
                activity.missing_recorders.insert(run.run);
            }
            if let Some(job) = &run.job {
                let live = activity.live_jobs.entry(job.clone()).or_default();
                let lead = run.step.as_deref() == Some(PLAN)
                    && run.purpose == crate::commands::start::LEAD
                    && run.parent.is_none()
                    && run.packet.is_none();
                live.track(
                    lead.then_some(run.run),
                    run.packet.as_deref(),
                    run.interruption,
                );
                live.orphaned |= missing;
            }
        }
        let reporting: Vec<_> = runs
            .iter()
            .filter(|run| run.status == "running" && run.purpose != "prompt-improve")
            .map(|run| run.run)
            .collect();
        for update in store.recent_updates(&reporting)? {
            activity
                .reports
                .entry(update.run)
                .or_default()
                .include(update);
        }
        Ok(activity)
    }

    /// A run can still hold its checkout after the job or its packet was accepted.
    pub(super) fn run_state<'a>(
        &self,
        run: &'a RunRecord,
        job_status: Option<&str>,
        packet_status: Option<&str>,
    ) -> &'a str {
        if self.missing_recorders.contains(&run.run) {
            "orphaned"
        } else if run.status == "running" && job_status == Some("stopping") {
            "stopping"
        } else if run.status == "running" && run.interruption.is_some() {
            "pausing"
        } else if run.status == "running"
            && (job_status == Some("wrapping_up")
                || packet_status.is_some_and(crate::commands::packets::finished))
        {
            "wrapping_up"
        } else if run.interruption == Some(Interruption::Halted) {
            "halted"
        } else if run.interruption == Some(Interruption::Stopped) && job_status == Some("stopped") {
            "stopped"
        } else if self.pending.contains(&run.run) {
            "paused"
        } else {
            &run.status
        }
    }

    pub(super) fn live(&self, job: &str) -> bool {
        self.live_jobs.contains_key(job)
    }

    pub(super) fn lead(&self, job: &str) -> Option<i64> {
        self.live_jobs.get(job)?.lead
    }

    /// A resumed agent keeps its number. Commands still need the latest run.
    pub(super) fn turn_label(&self, run: i64) -> String {
        let agent = self.recovery.agent(run);
        if agent == run {
            format!("run {run}")
        } else {
            format!("agent {agent} · run {run}")
        }
    }

    pub(super) fn observe(
        &mut self,
        store: &Store,
        job: &JobRecord,
        view: View,
    ) -> Result<Observation, Error> {
        let phase = job.status.as_str();
        let active = self.live_jobs.get(&job.id);
        let live = active.is_some();
        let member = self.members.get(&job.id);
        let planning = phase == "written" && member.is_some();
        let check_packets = check_packets(phase);
        // A stop closes the job before every packet writer has drained.
        let packets = if view == View::Terminal
            || check_packets
            || planning
            || active.is_some_and(LiveJob::has_packets)
        {
            store.packets(&job.id)?
        } else {
            Vec::new()
        };
        // A failed preparation may leave only the cleanup receipts, with
        // neither a live run nor a completed result to list.
        let steps = if view == View::Terminal
            || matches!(phase, "cleaning" | "awaiting_delivery")
            || (phase == "finished" && job.apply_mode.as_deref() != Some("ask"))
        {
            store.clean_steps(&job.id)?
        } else {
            Vec::new()
        };
        let stale = check_packets
            && packets.iter().any(|p| match p.status.as_str() {
                "running" => p.run_id.is_none_or(|id| !self.live_runs.contains(&id)),
                "paused" | "failed" | "unfinished" => true,
                _ => false,
            });
        let held = member.is_some_and(|m| m.stopped);

        // A historical folder can become unreadable without affecting other
        // jobs. Recovery still needs a successful lock check before proceeding.
        let folder = if live {
            Folder::Available
        } else {
            match Folder::inspect(Path::new(&job.dir)) {
                Ok(folder) => folder,
                Err(Error::Io { .. }) => {
                    let mut unavailable = Observation::new(packets, steps, &[]);
                    unavailable.status = "unavailable".into();
                    return Ok(unavailable);
                }
                Err(error) => return Err(error),
            }
        };
        let presence = Presence {
            master: member.map(|m| m.master),
            held,
            live: active,
            folder,
        };
        let sessions = if stale
            || phase == "cleaning"
            || presence.check_turn(phase)
            || presence.check_lead(phase)
        {
            store.sessions(&job.id)?
        } else {
            Vec::new()
        };
        let mut view = Observation::new(packets, steps, &sessions);
        view.project(job, &sessions, presence);
        if let Some((run, _)) = view.interruption {
            self.pending.insert(run);
        }
        for packet in view
            .packets
            .iter()
            .filter(|packet| packet.status == "paused")
        {
            self.pending
                .extend(packet_work(&sessions, &packet.id).interrupted_runs());
        }
        Ok(view)
    }

    /// The foreground retry also takes a master slot. Never suggest it while
    /// a recorder, a folder lock or an explicit stop still holds the job.
    pub(super) fn next(
        &self,
        store: &Store,
        job: &JobRecord,
        observed: &Observation,
    ) -> Result<Option<String>, Error> {
        let id = &job.id;
        if observed.handoff.workflow.is_none() || self.live(id) {
            return Ok(None);
        }
        if !matches!(
            observed.status.as_str(),
            "awaiting_delivery"
                | "verified"
                | "clean_pending"
                | "review_pending"
                | "delivery_pending"
                | "delivery_failed"
                | "not_applied"
                | "failed"
                | "paused"
        ) {
            return Ok(None);
        }
        if let Some(member) = self.members.get(id) {
            match store.require_job_slot(id) {
                Ok(()) => {}
                Err(Error::MasterLimit { master, .. }) => {
                    return Ok(Some(format!("super-code master wait {master}")));
                }
                Err(Error::Io { .. }) => {
                    return Ok(Some(format!("super-code master status {}", member.master)));
                }
                Err(error) => return Err(error),
            }
        }
        Ok(Some(Handoff::next(job)))
    }
}
