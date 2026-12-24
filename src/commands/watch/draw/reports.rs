//! Provides selected agent updates, to support live monitoring so that a tool
//! call never displaces the agent's latest report.

use super::super::activity::report_text;
use super::data::WatchData;
use crate::store::RunRecord;

impl WatchData {
    fn retry(&self, run: &RunRecord) -> Option<String> {
        let next = *self.activity.retries.get(&run.run)?;
        let next = self.current(next)?;
        Some(format!(
            "retried by run {} · {}",
            next.run,
            self.run_state(next)
        ))
    }

    pub(super) fn run_hint(&self, run: &RunRecord) -> String {
        let turn = self.activity.turn_label(run.run);
        if let Some(report) = self.activity.reports.get(&run.run) {
            if let Some(message) = report.messages.first() {
                return format!("{turn} · {}", message.text);
            }
            return format!("{turn} · {}", report.description());
        }
        if run.interruption.is_some() {
            return self.run_detail(run);
        }
        if run.status == "completed"
            && run.purpose != "prompt-improve"
            && let Some(text) = run.final_message.as_deref()
        {
            let answer = super::readable::answer(run, text);
            let preview = report_text(&super::readable::preview(&answer));
            if !preview.is_empty() {
                return format!("{turn} · {preview}");
            }
        }
        format!("{turn} · {}", run.label.as_deref().unwrap_or(&run.purpose))
    }

    pub(super) fn run_detail(&self, run: &RunRecord) -> String {
        let turn = self.activity.turn_label(run.run);
        if let Some(report) = self.activity.reports.get(&run.run) {
            return format!("{} · {turn}", report.description());
        }
        if let Some(reason) = run.interruption {
            let mut detail = reason.as_str().to_owned();
            if let Some(retry) = self.retry(run) {
                detail.push_str(&format!(" · {retry}"));
            }
            return format!("{turn} · {detail}");
        }
        format!("{turn}  {}", run.purpose)
    }

    pub(super) fn report_facts(&self, run: &RunRecord) -> Vec<(&'static str, String)> {
        let mut facts = Vec::new();
        if let Some(report) = self.activity.reports.get(&run.run) {
            for message in &report.messages {
                facts.push((
                    "report",
                    format!("{} · {}", time(&message.at), message.text),
                ));
            }
            if report.kind != "text" {
                facts.insert(
                    facts.len().min(1),
                    (
                        "activity",
                        format!("{} · {}", time(&report.at), report.description()),
                    ),
                );
            }
        }
        if let Some(reason) = run.interruption {
            facts.push(("interruption", reason.as_str().into()));
        }
        if matches!(run.status.as_str(), "failed" | "killed") {
            let mut outcome = run.status.clone();
            if let Some(code) = run.exit_code {
                outcome.push_str(&format!(" · exit {code}"));
            }
            facts.push(("outcome", outcome));
        }
        if let Some(retry) = self.retry(run) {
            facts.push(("retry", retry));
        }
        facts
    }
}

fn time(at: &str) -> String {
    at.get(11..19)
        .map_or_else(|| at.to_owned(), |time| format!("{time}Z"))
}
