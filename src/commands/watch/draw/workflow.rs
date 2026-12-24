//! Provides the eight stages of a job, to support demonstrations in watch so that
//! the selected job's next step is visible without opening any agent.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::data::{JobData, WatchData};
use super::theme;
use super::view::ellipsis;
use crate::commands::packets;

/// Keep the complete sentence short enough for half a typical terminal.
pub(in crate::commands::watch) const STEPS: [(&str, &str); 8] = [
    ("Brief", "Define the goal."),
    ("Plan", "Split work by feature."),
    ("Prepare", "Set tasks and checks."),
    ("Build", "Implement and test."),
    ("Merge", "Combine the branches."),
    ("Verify", "Retest and commit."),
    ("Review", "Refine and recheck."),
    ("Deliver", "Keep, open PR or merge."),
];

const DONE: Color = Color::Indexed(114);
const CURRENT: Color = Color::Indexed(220);
const PENDING: Color = Color::Indexed(245);

/// The number of completed stages is also the index of the next one.
/// A run ending does not prove its packet passed. Likewise a merged
/// worktree still has to pass the combined checks.
struct Progress {
    done: usize,
    paused: bool,
    waiting: bool,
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
        let failed = job.packets.iter().any(|p| {
            matches!(
                p.status.as_str(),
                "blocked" | "failed" | "stopped" | "unfinished" | "paused"
            )
        });
        let building = job.packets.iter().any(|p| p.status == "running");
        let done = match status {
            _ if observed == "not_applied" => 7,
            "finished" | "applied" => STEPS.len(),
            "removed" if more.is_some_and(|more| more.delivered.is_some()) => STEPS.len(),
            "awaiting_delivery" => 7,
            "verified" | "cleaning" => 6,
            "merged" if complete < total => 3,
            "merged" => 5,
            "ended" | "running" | "confirmed" if total > 0 && total == complete => 4,
            "confirmed" | "running" | "ended" => 3,
            _ if job.base.is_some() => 3,
            _ if total > 0 || more.is_some_and(|more| more.planned) => 2,
            _ if more.is_some_and(|more| more.brief) => 1,
            _ => 0,
        };
        let stopped = matches!(
            observed,
            "blocked"
                | "stopped"
                | "stopping"
                | "removed"
                | "pausing"
                | "unavailable"
                | "paused"
                | "failed"
                | "orphaned"
                | "missing"
                | "partial"
                | "not_applied"
        );
        let paused = done < STEPS.len()
            && (stopped
                || (done == 3 && (status == "ended" || (failed && !building)))
                || !data.halts.is_empty()
                || data.unreadable.is_some());
        let waiting = matches!(
            observed,
            "wrapping_up" | "awaiting_delivery" | "review" | "assigned" | "revise"
        ) || (done == 4 && !building);
        let mut note = match STEPS.get(done) {
            None => match more.and_then(|more| more.delivered.as_deref()) {
                Some("pr") => "Pull request opened",
                Some("pr_merged") => "Pull request merged",
                Some("kept") => "Branch kept locally",
                Some("merged" | "applied") => "Merged",
                _ => "Complete",
            }
            .to_owned(),
            Some((name, _)) if observed == "pausing" => format!("Pausing at {name}"),
            Some((name, _)) if observed == "stopping" => format!("Stopping at {name}"),
            Some((name, _)) if paused => format!("Paused at {name}"),
            Some(_) if observed == "wrapping_up" && done == 4 => {
                "Built · waiting for agents".to_owned()
            }
            Some(_) if observed == "wrapping_up" && done == 7 => {
                "Ready · waiting for agents".to_owned()
            }
            Some((name, _)) if observed == "wrapping_up" => format!("Waiting at {name}"),
            Some(_) if done == 7 && observed == "busy" => "Delivery locked".to_owned(),
            Some(_) if done == 7 => "Awaiting delivery choice".to_owned(),
            Some((name, _)) if waiting => format!("Next · {name}"),
            Some(_) if done == 3 && total > 0 => format!("Build · {complete}/{total} complete"),
            Some((name, _)) => format!("Now · {name}"),
        };
        if done >= 4 {
            let partial = job
                .packets
                .iter()
                .filter(|p| p.status == "done_with_shortfalls")
                .count();
            let unaddressed = job
                .outcomes
                .iter()
                .filter(|o| o.ends_with(" not-done"))
                .count();
            if partial + unaddressed > 0 {
                note.push_str(" · See shortfalls");
            }
        }
        Self {
            done,
            paused,
            waiting,
            note,
        }
    }

    fn step(&self, index: usize, width: usize) -> Vec<Span<'static>> {
        let (name, description) = STEPS[index];
        let (marker, color, style) = if index < self.done {
            ("✓ ", DONE, Style::new())
        } else if index == self.done && self.waiting && !self.paused {
            ("◇ ", CURRENT, Style::new().fg(CURRENT))
        } else if index == self.done && !self.paused {
            (
                "▶ ",
                CURRENT,
                Style::new().fg(CURRENT).add_modifier(Modifier::BOLD),
            )
        } else if index == self.done {
            ("■ ", PENDING, theme::halt())
        } else {
            ("○ ", PENDING, theme::dim())
        };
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
        Some("cleaning") => "reviewing",
        Some("awaiting_delivery") => "ready",
        Some(other) => other,
        None => "preparing",
    }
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
    let title = if width < 46 {
        format!("Workflow {}/{}  ", progress.done, STEPS.len())
    } else {
        format!("Workflow  {}/{} done  ", progress.done, STEPS.len())
    };
    let note_style = match (progress.paused, progress.done == STEPS.len()) {
        (true, _) => theme::halt(),
        (_, true) => Style::new().fg(DONE),
        _ => Style::new().fg(CURRENT),
    };
    let mut lines = vec![Line::from(vec![
        Span::styled(ellipsis(&title, width), theme::header()),
        Span::styled(
            ellipsis(&progress.note, width.saturating_sub(title.len())),
            note_style,
        ),
    ])];
    // Two numbered columns read down then across. Keep the second close
    // to the first on ultrawide displays, and one sentence per line on narrow ones.
    let split = width >= 76;
    let rows = if split { STEPS.len() / 2 } else { STEPS.len() };
    let column = if split { (width / 2).min(52) } else { width };
    for index in 0..rows {
        let mut line = Line::from(progress.step(index, column));
        if split {
            line.push_span(" ".repeat(column.saturating_sub(line.width())));
            for span in progress.step(index + rows, column) {
                line.push_span(span);
            }
        }
        lines.push(line);
    }
    lines
}
