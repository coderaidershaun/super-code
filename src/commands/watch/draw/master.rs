//! Provides a master's job list, to support supervision so that the lead sees
//! which assignments need attention without opening every agent.

use super::data::{JobData, WatchData};
use super::nav::{Kind, Node};
use super::view::{RowText, counted, dash, hit_text, spend_text, total_text};
use super::workflow;
use crate::commands::master::active_state;

#[derive(Debug, Default)]
struct Overview {
    jobs: Vec<String>,
    done: usize,
    unread: i64,
    occupied: usize,
    activity: Option<&'static str>,
    limit: Option<i64>,
    stopped: bool,
    halted: bool,
}

impl Overview {
    fn state(&self) -> &'static str {
        if self.stopped && self.occupied > 0 {
            "stopping"
        } else if self.stopped {
            "stopped"
        } else if self.halted {
            "halted"
        } else if let Some(state) = self.activity {
            state
        } else if self.jobs.is_empty() {
            "planning"
        } else if self.done == self.jobs.len() {
            "jobs done"
        } else {
            "attention"
        }
    }

    fn description(&self) -> String {
        let mut text = counted(self.jobs.len(), "job", "jobs");
        if self.unread > 0 {
            text.push_str(&format!(" · {} unread", self.unread));
        }
        if let Some(limit) = self.limit {
            let unit = if limit == 1 { "slot" } else { "slots" };
            text.push_str(&format!(" · {}/{limit} {unit} in use", self.occupied));
        } else {
            let slots = counted(self.occupied, "slot", "slots");
            text.push_str(&format!(" · {slots} in use"));
        }
        text
    }
}

impl WatchData {
    pub(super) fn job_detail(&self, job: &JobData) -> String {
        let label = self
            .activity
            .members
            .get(&job.id)
            .map(|member| &member.label)
            .or(job.request.as_ref());
        let mut detail = label.cloned().unwrap_or_else(dash);
        if let Some(count) = self.activity.unread.get(&job.id) {
            detail = format!("{count} unread · {detail}");
        }
        detail
    }

    fn overview(&self, master: i64) -> Option<Overview> {
        let empty = self.activity.empty_masters.get(&master);
        let mut summary = Overview {
            limit: self.activity.job_limits.get(&master).copied(),
            halted: !self.halts.is_empty(),
            stopped: empty.copied().unwrap_or(false),
            ..Overview::default()
        };
        let mut open = Vec::new();
        for child in self.children(Some(&Node::Master(master))) {
            let Node::Job(id) = child else { continue };
            let job = self.job(&id)?;
            summary.stopped = self.activity.members.get(&id)?.stopped;
            if self.has_open_work(&Node::Job(id.clone())) {
                open.push(job.status.as_deref().unwrap_or("running"));
            }
            summary.unread += self.activity.unread.get(&id).copied().unwrap_or(0);
            let state = workflow::state(job);
            let mut line = format!(
                "{id} · {} · {}",
                self.job_detail(job),
                super::view::state_label(state)
            );
            if let Some(run) = self.activity.lead(&id) {
                line.push_str(&format!(" · code-lead {}", self.activity.turn_label(run)));
            }
            if let Some((run, reason)) = self.details.get(&id).and_then(|more| more.interruption) {
                line.push_str(&format!(
                    " · {} {}",
                    self.activity.turn_label(run),
                    reason.as_str()
                ));
            }
            summary.jobs.push(line);
            summary.done += usize::from(matches!(state, "finished" | "applied"));
        }
        summary.occupied = open.len();
        summary.activity = active_state(open.into_iter());
        (empty.is_some() || !summary.jobs.is_empty()).then_some(summary)
    }

    pub(super) fn master_row(&self, id: i64) -> Option<RowText> {
        let summary = self.overview(id)?;
        let spent = self.spent(&Node::Master(id));
        Some(RowText {
            kind: Kind::Master,
            name: id.to_string(),
            pattern: None,
            word: None,
            state: summary.state().into(),
            is_live: summary.state() == "running",
            model: dash(),
            time: dash(),
            tokens: total_text(&spent),
            spend: spend_text(&spent),
            hit: hit_text(spent.tokens),
            detail: summary.description(),
            skill_count: None,
        })
    }

    pub(super) fn master_facts(&self, id: i64) -> Vec<(&'static str, String)> {
        let Some(summary) = self.overview(id) else {
            return Vec::new();
        };
        let state = summary.state();
        let mut facts = vec![("status", state.into()), ("jobs", summary.description())];
        if state == "jobs done" {
            facts.push((
                "review",
                "Check the saved request for dependent work and final verification.".into(),
            ));
        }
        let instruction = match state {
            "stopping" | "pausing" | "halted" | "running" | "busy" | "orphaned" | "wrapping_up" => {
                ("check", format!("super-code master status {id}"))
            }
            "stopped" => (
                "resume",
                format!("super-code master resume {id} --release-stop"),
            ),
            _ => ("resume", format!("super-code master resume {id}")),
        };
        facts.push(instruction);
        facts.extend(super::view::spend_fact(&self.spent(&Node::Master(id))));
        facts.extend(summary.jobs.into_iter().map(|job| ("job", job)));
        facts
    }
}
