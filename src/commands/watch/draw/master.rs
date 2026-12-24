//! Provides a master's job list, to support supervision so that the lead sees
//! which assignments need attention without opening every agent.

use super::data::{JobData, WatchData};
use super::nav::{Kind, Node};
use super::view::{RowText, counted, dash, hit_text, spend_text, total_text};
use super::workflow;

#[derive(Debug, Default)]
struct Overview {
    jobs: Vec<String>,
    done: usize,
    unread: i64,
    live: usize,
    limit: Option<i64>,
    stopped: bool,
    halted: bool,
}

impl Overview {
    fn state(&self) -> &'static str {
        if self.stopped && self.live > 0 {
            "stopping"
        } else if self.stopped {
            "stopped"
        } else if self.halted {
            "halted"
        } else if self.live > 0 {
            "running"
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
        text.push_str(&format!(" · {} active", self.live));
        if let Some(limit) = self.limit {
            text.push_str(&format!(" · limit {limit}"));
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
        for child in self.children(Some(&Node::Master(master))) {
            let Node::Job(id) = child else { continue };
            let job = self.job(&id)?;
            summary.stopped = self.activity.members.get(&id)?.stopped;
            summary.live += usize::from(self.is_live(&Node::Job(id.clone())));
            summary.unread += self.activity.unread.get(&id).copied().unwrap_or(0);
            let state = workflow::state(job);
            let mut line = format!("{id} · {} · {state}", self.job_detail(job));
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
            is_live: summary.live > 0,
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
            "stopping" | "halted" | "running" => {
                ("check", format!("super-code master status {id}"))
            }
            "stopped" => (
                "resume",
                format!("super-code master resume {id} --release-stop"),
            ),
            _ => ("resume", format!("super-code master resume {id}")),
        };
        facts.push(instruction);
        facts.extend(summary.jobs.into_iter().map(|job| ("job", job)));
        facts
    }
}
