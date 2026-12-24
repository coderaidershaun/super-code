//! Provides the stages of a job, to support demonstrations in watch so that
//! the selected job's next step is visible without opening any agent.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::data::{JobData, WatchData};
use super::theme;
use super::view::ellipsis;
use crate::commands::master::Workflow;
use crate::commands::packets;

/// Keep the complete sentence short enough for half a typical terminal.
pub(in crate::commands::watch) const STEPS: [(&str, &str); 9] = [
    ("Brief", "Define the goal."),
    ("Plan", "Split work by feature."),
    ("Prepare", "Set tasks and checks."),
    ("Build", "Implement and test."),
    ("Merge", "Combine the branches."),
    ("Verify", "Retest and commit."),
    ("Clean", "Refine and recheck."),
    ("Review", "Independent review."),
    ("Deliver", "Keep, open PR or merge."),
];

const DONE: Color = Color::Indexed(114);
const CURRENT: Color = Color::Indexed(220);
const PENDING: Color = Color::Indexed(245);

#[derive(PartialEq, Eq)]
enum Indicator {
    Active,
    Waiting,
    Blocked,
    Complete,
}

/// The number of completed stages is also the index of the next one.
/// A run ending does not prove its packet passed. Likewise a merged
/// worktree still has to pass the combined checks.
struct Progress {
    done: usize,
    indicator: Indicator,
    skipped_review: bool,
    local_only: bool,
    note: String,
}

impl Progress {
    fn of(data: &WatchData, job: &JobData) -> Self {
        let more = data.details.get(&job.id);
        let observed = job.status.as_deref().unwrap_or("preparing");
        let status = more
            .and_then(|details| details.phase.as_deref())
            .unwrap_or(observed);
        let total = job.packets.len();
        let complete = job
            .packets
            .iter()
            .filter(|p| packets::finished(&p.status))
            .count();
        let workflow = more.and_then(|details| details.handoff.workflow);
        let done = match status {
            _ if observed == "not_applied" => 8,
            _ if workflow == Some(Workflow::Deliver) => 8,
            _ if workflow == Some(Workflow::Review) => 7,
            "finished" | "applied" => STEPS.len(),
            "removed" if more.is_some_and(|more| more.delivered.is_some()) => STEPS.len(),
            "awaiting_delivery" | "delivery_pending" | "delivery_failed" | "delivering" => 8,
            "reviewing" | "review_pending" => 7,
            "verified" | "cleaning" | "clean_pending" => 6,
            "merged" if complete < total => 3,
            "merged" => 5,
            "ended" | "running" | "confirmed" if total > 0 && total == complete => 4,
            "confirmed" | "running" | "ended" => 3,
            _ if job.base.is_some() => 3,
            _ if total > 0 || more.is_some_and(|more| more.planned) => 2,
            _ if more.is_some_and(|more| more.brief) => 1,
            _ => 0,
        };
        let (indicator, mut note) = describe(data, job, status, observed, done, complete);
        if matches!(
            observed,
            "delivery_pending" | "delivery_failed" | "clean_pending" | "review_pending"
        ) && data.halts.is_empty()
            && data.unreadable.is_none()
            && let Some(next) = more.and_then(|details| details.next.as_deref())
        {
            note.push_str(&format!(" · {next}"));
        }
        if done >= 4
            && (job
                .packets
                .iter()
                .any(|p| p.status == "done_with_shortfalls")
                || job.outcomes.iter().any(|o| o.ends_with(" not-done")))
        {
            note.push_str(" · See shortfalls");
        }
        Self {
            done,
            indicator,
            skipped_review: more
                .and_then(|d| d.handoff.review.as_deref())
                .is_some_and(|result| !matches!(result, "done" | "nothing")),
            local_only: more.is_some_and(|d| d.handoff.local_only),
            note,
        }
    }

    fn mark(&self, index: usize) -> (&'static str, Color, Style) {
        if index == 7 && self.skipped_review {
            ("– ", PENDING, theme::dim())
        } else if index < self.done {
            ("✓ ", DONE, Style::new())
        } else if index > self.done {
            ("○ ", PENDING, theme::dim())
        } else {
            match self.indicator {
                Indicator::Waiting => ("◇ ", CURRENT, Style::new().fg(CURRENT)),
                Indicator::Active => (
                    "▶ ",
                    CURRENT,
                    Style::new().fg(CURRENT).add_modifier(Modifier::BOLD),
                ),
                Indicator::Blocked => ("■ ", PENDING, theme::halt()),
                Indicator::Complete => ("✓ ", DONE, Style::new()),
            }
        }
    }

    fn step(&self, index: usize, width: usize) -> Vec<Span<'static>> {
        let (name, mut description) = STEPS[index];
        if index == 8 && self.local_only {
            description = "Keep or merge locally.";
        }
        let (marker, color, style) = self.mark(index);
        let number = index + 1;
        let label = format!("{number} {name:<7} ");
        let room = width.saturating_sub(2 + label.len());
        let mut spans = vec![
            Span::styled(marker, Style::new().fg(color)),
            Span::styled(ellipsis(&label, width.saturating_sub(2)), style),
        ];
        if room > 0 {
            spans.push(Span::styled(
                ellipsis(description, room),
                if index == self.done {
                    Style::new()
                } else {
                    theme::dim()
                },
            ));
        }
        spans
    }
}

/// Choose the headline and marker together. A hold or a lost connection
/// can interrupt the next stage but cannot undo a recorded delivery.
fn describe(
    data: &WatchData,
    job: &JobData,
    phase: &str,
    observed: &str,
    done: usize,
    complete: usize,
) -> (Indicator, String) {
    use Indicator::{Active, Blocked, Complete, Waiting};
    let Some((name, _)) = STEPS.get(done) else {
        let receipt = data
            .details
            .get(&job.id)
            .and_then(|d| d.delivered.as_deref());
        let note = match receipt {
            Some("pr") => "Pull request opened",
            Some("pr_merged") => "Pull request merged",
            Some("kept") => "Branch kept locally",
            Some("merged" | "applied") => "Merged",
            _ => "Complete",
        };
        return (Complete, note.into());
    };
    let blocked = |why: &str| (Blocked, format!("{why} at {name}"));
    if !data.halts.is_empty() {
        return blocked("Halted");
    }
    if data.unreadable.is_some() {
        return blocked("Last seen");
    }
    match observed {
        "pausing" => blocked("Pausing"),
        "stopping" => blocked("Stopping"),
        "stopped" => blocked("Stopped"),
        "removed" => blocked("Removed"),
        "failed" => blocked("Failed"),
        "halted" => blocked("Halted"),
        "blocked" => blocked("Blocked"),
        "paused" => blocked("Paused"),
        "missing" | "unavailable" => blocked("Unavailable"),
        "orphaned" => blocked("Recorder lost"),
        "partial" => blocked("Incomplete"),
        "not_applied" => (Blocked, "Delivery not applied".into()),
        "delivery_failed" => (Blocked, "Delivery prep failed".into()),
        "wrapping_up" if done == 4 => (Waiting, "Built · waiting for agents".into()),
        "wrapping_up" if done == 8 => (Waiting, "Ready · waiting for agents".into()),
        "wrapping_up" => (Waiting, format!("Waiting at {name}")),
        "busy" => (Waiting, format!("{name} locked")),
        "delivery_pending" => (Waiting, "Delivery prep pending".into()),
        "awaiting_delivery" => (Waiting, "Awaiting delivery choice".into()),
        "review" | "assigned" | "revise" | "verified" | "clean_pending" | "review_pending" => {
            (Waiting, format!("Next · {name}"))
        }
        _ if done == 4 && !job.packets.iter().any(|p| p.status == "running") => {
            (Waiting, format!("Next · {name}"))
        }
        _ if done == 3 && (phase == "ended" || interrupted_build(job)) => blocked("Paused"),
        _ if done == 3 && !job.packets.is_empty() => (
            Active,
            format!("Build · {complete}/{} complete", job.packets.len()),
        ),
        _ => (Active, format!("Now · {name}")),
    }
}

fn interrupted_build(job: &JobData) -> bool {
    !job.packets.iter().any(|p| p.status == "running")
        && job.packets.iter().any(|p| {
            matches!(
                p.status.as_str(),
                "blocked" | "failed" | "stopped" | "unfinished" | "paused"
            )
        })
}

pub(super) fn handoff_facts(data: &WatchData, job: &JobData) -> Vec<(&'static str, String)> {
    let mut facts = Vec::new();
    if let Some(details) = data.details.get(&job.id) {
        if let Some(next) = &details.next
            && data.unreadable.is_none()
        {
            if !data.halts.is_empty() {
                facts.push(("check", "super-code halt show".to_owned()));
            } else if job.status.as_deref() == Some("awaiting_delivery") {
                facts.push(("choice", next.clone()));
            } else {
                facts.push(("resume", next.clone()));
            }
        }
        if let Some(error) = &details.handoff.delivery_error {
            facts.push(("delivery", error.clone()));
        }
        if details.handoff.local_only && job.status.as_deref() == Some("awaiting_delivery") {
            facts.push(("delivery", "Local only · merge or keep".into()));
        }
        if let Some(result) = &details.handoff.review {
            let review = match result.as_str() {
                "nothing" => "No changes needed",
                "not-applicable" => "Skipped in the plan",
                "not-done" => "Not done",
                "unrecorded" => "No outcome recorded",
                other => other,
            };
            facts.push(("review", review.into()));
        }
    }
    for outcome in &job.outcomes {
        if let Some(concern) = outcome.strip_suffix(" not-done") {
            facts.push(("shortfall", format!("Clean · {concern} left unchanged")));
        }
    }
    facts
}

/// Use the same labels in the summary and in the jobs list. An orchestrator
/// exiting says nothing about whether it completed its checks.
pub(super) fn state(job: &JobData) -> &str {
    match job.status.as_deref() {
        Some("not_applied") => "unapplied",
        Some("written") => "planning",
        Some("ended")
            if !job.packets.is_empty()
                && job.packets.iter().all(|p| packets::finished(&p.status)) =>
        {
            "built"
        }
        Some("ended") => "paused",
        Some("merged") => "combined",
        Some("clean_pending") => "to clean",
        Some("review_pending") => "to review",
        Some("delivery_pending") => "to deliver",
        Some("delivery_failed") => "prep failed",
        Some("awaiting_delivery") => "ready",
        Some(other) => other,
        None => "preparing",
    }
}

pub(in crate::commands::watch) fn compact(data: &WatchData, id: &str) -> Vec<Span<'static>> {
    let Some(job) = data.job(id) else {
        return Vec::new();
    };
    let progress = Progress::of(data, job);
    STEPS
        .iter()
        .enumerate()
        .map(|(index, (name, _))| {
            let (mark, color, style) = progress.mark(index);
            Span::styled(format!("{mark}{name}"), Style::new().fg(color).patch(style))
        })
        .collect()
}

pub(in crate::commands::watch) fn headline(
    data: &WatchData,
    id: &str,
    width: usize,
) -> Line<'static> {
    let Some(job) = data.job(id) else {
        return Line::default();
    };
    let progress = Progress::of(data, job);
    let title = if width < 46 || progress.skipped_review {
        format!("Workflow {}/{}  ", progress.done, STEPS.len())
    } else {
        format!("Workflow  {}/{} done  ", progress.done, STEPS.len())
    };
    let note_style = match progress.indicator {
        Indicator::Blocked => theme::halt(),
        Indicator::Complete => Style::new().fg(DONE),
        Indicator::Active | Indicator::Waiting => Style::new().fg(CURRENT),
    };
    Line::from(vec![
        Span::styled(ellipsis(&title, width), theme::header()),
        Span::styled(
            ellipsis(&progress.note, width.saturating_sub(title.len())),
            note_style,
        ),
    ])
}

pub(in crate::commands::watch) fn job_lines(
    data: &WatchData,
    id: &str,
    width: u16,
) -> Vec<Line<'static>> {
    let Some(job) = data.job(id) else {
        return Vec::new();
    };
    let width = usize::from(width);
    let progress = Progress::of(data, job);
    let mut lines = vec![headline(data, id, width)];
    // Two numbered columns read down then across. Keep the second close
    // to the first on ultrawide displays, and one sentence per line on narrow ones.
    let split = width >= 76;
    let rows = if split {
        STEPS.len().div_ceil(2)
    } else {
        STEPS.len()
    };
    let column = if split { (width / 2).min(52) } else { width };
    for index in 0..rows {
        let mut line = Line::from(progress.step(index, column));
        if split && index + rows < STEPS.len() {
            line.push_span(" ".repeat(column.saturating_sub(line.width())));
            for span in progress.step(index + rows, column) {
                line.push_span(span);
            }
        }
        lines.push(line);
    }
    lines
}
