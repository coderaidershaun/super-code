//! Provides the scrollable summary, to support drilling into an agent so that
//! its assignments stay easy to find and every recorded detail is reachable.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Padding, Paragraph};

use super::data::WatchData;
use super::facts::{DECISIONS, DETAILS, USAGE};
use super::nav::{Nav, Node, Scroll};
use super::panel;
use super::view::{OPENED, ellipsis, text_width};
use super::{readable, theme, workflow};

pub(super) fn compact(nav: &Nav) -> bool {
    nav.has_list()
        && !nav.expanded
        && !nav.preview
        && matches!(nav.current(), Some(Node::Job(_) | Node::Run(_)))
}

pub(super) fn draw(
    frame: &mut Frame,
    body: Rect,
    data: &WatchData,
    nav: &Nav,
) -> (Option<Rect>, Scroll) {
    let Some(node) = nav.summary_node() else {
        return (Some(body), Scroll::default());
    };
    let list = nav.has_list() && !nav.expanded;
    let compact = compact(nav);
    let wide = list && !compact && body.width >= 160 && body.height >= 4;
    let width = if wide {
        76
    } else {
        body.width.saturating_sub(4)
    };
    if width == 0 || (list && !wide && body.height < 7) {
        return (Some(body), Scroll::default());
    }
    let home = nav.current().is_none();
    let (title, full_name) = title(data, node, usize::from(width));
    let (lines, header) = lines(data, node, width, nav, full_name);
    let (area, rows) = if !list {
        (body, None)
    } else if compact {
        // A partial row of stages can hide the current one. The headline names it.
        let height = if body.height >= header + 6 { header } else { 1 };
        let [summary, table] =
            Layout::vertical([Constraint::Length(height), Constraint::Min(0)]).areas(body);
        (summary, Some(table))
    } else if wide {
        let [table, details] =
            Layout::horizontal([Constraint::Min(80), Constraint::Length(80)]).areas(body);
        (details, Some(table))
    } else {
        let [details, table] = stacked(body, nav.rows.len(), home);
        (details, Some(table))
    };
    let framed = !compact && area.height > 2;
    let mut block = if framed {
        panel(title)
    } else {
        Block::new().padding(Padding::horizontal(2))
    };
    let scroll = nav
        .scroll
        .resized(lines.len(), usize::from(block.inner(area).height));
    if nav.preview && nav.selected_node().is_some() && width >= 54 {
        block = block.title_bottom(Line::styled(" Preview ", theme::header()));
    }
    if framed && scroll.total > scroll.room && scroll.room > 0 {
        block = block.title_bottom(position(scroll, width).right_aligned());
    }
    let visible = lines
        .into_iter()
        .skip(scroll.offset)
        .take(scroll.room)
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(visible).block(block), area);
    (rows, scroll)
}

/// The preview stays put as the selection moves between short and long entries.
fn stacked(body: Rect, count: usize, home: bool) -> [Rect; 2] {
    let rows = u16::try_from(count)
        .unwrap_or(u16::MAX)
        .saturating_add(3)
        .max(4);
    let height = if home {
        body.height.saturating_sub(rows).clamp(7, 14)
    } else {
        (body.height / 3).clamp(5, 10)
    }
    .min(body.height - 4);
    let fixed = Constraint::Length(height);
    let rest = Constraint::Min(0);
    if home {
        let [table, details] = Layout::vertical([rest, fixed]).areas(body);
        [details, table]
    } else {
        Layout::vertical([fixed, rest]).areas(body)
    }
}

fn overview(data: &WatchData, id: &str, width: usize) -> Vec<Line<'static>> {
    let mut lines = vec![workflow::headline(data, id, width)];
    let stages = workflow::compact(data, id);
    let row_width = |row: &[Span<'_>]| row.iter().map(Span::width).sum::<usize>();
    // Balance the rows so one long label never leaves the last step alone.
    let Some(per_row) = (1..=3)
        .map(|count| workflow::STEPS.len().div_ceil(count))
        .find(|&count| {
            stages
                .chunks(count)
                .all(|row| row_width(row) + row.len() - 1 <= width)
        })
    else {
        return lines;
    };
    for row in stages.chunks(per_row) {
        let gap = (width - row_width(row)) / (row.len() - 1).max(1);
        let separator = match gap {
            1 | 2 => " ".repeat(gap),
            3 | 4 => " › ".to_owned(),
            _ => "  ›  ".to_owned(),
        };
        let mut line = Line::default();
        for (index, stage) in row.iter().enumerate() {
            if index > 0 {
                line.push_span(Span::styled(separator.clone(), theme::faint()));
            }
            line.push_span(stage.clone());
        }
        lines.push(line);
    }
    lines
}

/// A job's request or an agent's label occupies the border, keeping the
/// status, model and assigned skills together at the top of the body.
fn title(data: &WatchData, node: &Node, width: usize) -> (Line<'static>, bool) {
    let kind = data.kind(node);
    let (number, name) = match node {
        Node::Master(id) => (id.to_string(), None),
        Node::Lead(id) => (format!("of job {id}"), None),
        Node::Job(id) => (
            id.clone(),
            data.job(id).and_then(|job| job.request.as_deref()),
        ),
        Node::Run(id) => (
            format!("#{}", data.activity.recovery.current(*id)),
            data.current(*id)
                .map(|run| run.label.as_deref().unwrap_or(&run.purpose)),
        ),
    };
    let mut line = Line::from(vec![
        Span::raw(" "),
        Span::styled(kind.name(), theme::kind(kind)),
        Span::styled(format!(" {number} "), theme::id()),
    ]);
    let room = width.saturating_sub(line.width() + 3);
    if let Some(name) = name.filter(|_| room > 1) {
        line.push_span(Span::styled("· ", theme::dim()));
        line.push_span(ellipsis(name, room));
        line.push_span(" ");
    }
    (
        line,
        name.is_some_and(|name| room > 1 && text_width(name) <= room),
    )
}

/// Keep the line range visible, even when only the short hint fits.
fn position(scroll: Scroll, width: u16) -> Line<'static> {
    let range = format!(
        "{}–{}/{}",
        scroll.offset + 1,
        scroll.offset + scroll.room,
        scroll.total
    );
    let room = usize::from(width).saturating_sub(text_width(&range) + 2);
    let hint = ["[ ] scroll   PgUp PgDn   ", "[ ] scroll   ", "[ ] ", ""]
        .into_iter()
        .find(|hint| hint.len() <= room)
        .unwrap_or("");
    Line::from(vec![
        Span::raw(" "),
        Span::styled(hint, theme::key()),
        Span::styled(range, theme::id()),
        Span::raw(" "),
    ])
}

fn lines(
    data: &WatchData,
    node: &Node,
    width: u16,
    nav: &Nav,
    full_name: bool,
) -> (Vec<Line<'static>>, u16) {
    let mut lines = Vec::new();
    let preview = nav.current().is_none() && !nav.expanded;
    let compact = compact(nav);
    let header = if compact && let Node::Job(id) = node {
        lines = overview(data, id, usize::from(width));
        lines.len() as u16
    } else {
        2
    };
    let run = match node {
        Node::Run(id) => data.current(*id),
        _ => None,
    };
    for (label, value) in data.facts(node) {
        let (label, value, style) = match label {
            DECISIONS if preview => break,
            DECISIONS | USAGE | DETAILS => {
                lines.push(Line::styled(label, theme::header()));
                continue;
            }
            "status" if compact && matches!(node, Node::Job(_)) => continue,
            "status" => {
                let value = match node {
                    Node::Job(id) => data.job(id).map(workflow::state).unwrap_or(&value),
                    _ => &value,
                };
                let (mark, style) = match run {
                    Some(run) => theme::run_status(data.run_state(run)),
                    None => theme::job_status(value),
                };
                let status = match value {
                    "review" => "needs review",
                    "unapplied" => "result not applied",
                    "ready" => "ready for delivery",
                    "busy" => "locked · workflow holds the job folder",
                    other => super::view::state_label(other),
                };
                (label, format!("{mark} {status}"), style)
            }
            "request" if full_name && !compact => continue,
            "packet" if preview && matches!(node, Node::Job(_)) => break,
            "assigned" | "files opened" if preview => continue,
            "validation" | "stopped" | "shortfall" | "recorder" | "interruption" => {
                (label, value, theme::halt())
            }
            "inbox" | "resume" => (label, value, theme::accent()),
            "assigned" => {
                let count = match node {
                    Node::Master(_) => 0,
                    Node::Job(id) | Node::Lead(id) => {
                        data.lead_skills(id).map_or(0, <[String]>::len)
                    }
                    Node::Run(_) => run.map_or(0, |run| run.skills.len()),
                };
                let inline = run
                    .and_then(|run| run.skills_from.as_deref())
                    .is_some_and(|source| source.starts_with("concern:"));
                let name = if inline { "inline" } else { "skills" };
                let label = format!("{name} ({count})");
                push_fact(&mut lines, width, &label, &value, theme::accent());
                continue;
            }
            "model" => {
                let style = theme::model(&value);
                (label, value, style)
            }
            // The assignment and the agent's task are already at the top.
            "it said why" => continue,
            "skills" => {
                let Some(source) = run
                    .filter(|run| !run.skills.is_empty())
                    .and_then(|run| run.skills_from.as_deref())
                else {
                    continue;
                };
                ("skill source", source.to_owned(), Style::new())
            }
            _ if value == "-" => continue,
            "checks" => (label, readable::checks(&value), Style::new()),
            "tier" => {
                let Some(run) = run else { continue };
                if let Some(tier) = run.purpose.strip_prefix("tier-") {
                    push_fact(&mut lines, width, label, tier, Style::new());
                }
                if crate::commands::chosen::other_model(run).is_some() {
                    push_fact(&mut lines, width, "requested", &run.model, theme::halt());
                }
                continue;
            }
            "it said" => ("rationale", value, Style::new()),
            _ => (label, value, Style::new()),
        };
        push_fact(&mut lines, width, label, &value, style);
        if label == "status"
            && let Node::Job(id) = node
        {
            if !preview {
                lines.extend(workflow::job_lines(data, id, width));
            } else {
                lines.extend(overview(data, id, usize::from(width)));
                let mut active = data
                    .below(node)
                    .into_iter()
                    .filter_map(|(child, _)| match child {
                        Node::Run(id) => data.current(id).filter(|run| run.status == "running"),
                        _ => None,
                    })
                    .peekable();
                if active.peek().is_some() {
                    lines.push(Line::styled("Open agents", theme::header()));
                }
                for run in active.take(3) {
                    let name = run.label.as_deref().unwrap_or(&run.purpose);
                    let state = data.run_state(run);
                    let (mark, style) = theme::activity_mark(state);
                    let label = format!("{mark} #{}", run.run);
                    let task = format!(
                        "{} · {} · {}",
                        super::view::state_label(state),
                        name,
                        super::view::duration_text(run.elapsed_ms)
                    );
                    push_fact(&mut lines, width, &label, &task, style);
                    if let Some(report) = data.activity.reports.get(&run.run) {
                        let update = report
                            .messages
                            .first()
                            .map_or_else(|| report.description(), |message| message.text.clone());
                        let room = usize::from(width).saturating_sub(15);
                        push_fact(
                            &mut lines,
                            width,
                            "",
                            &ellipsis(&update, room),
                            Style::new(),
                        );
                    }
                }
            }
        }
    }
    (lines, header)
}

/// Labels stay in a single column. Long values wrap underneath their own
/// start instead of losing a session id, skill name or check off the right.
fn push_fact(lines: &mut Vec<Line<'static>>, width: u16, label: &str, value: &str, style: Style) {
    let width = usize::from(width);
    let indent = (width / 3).clamp(7, 15).min(width.saturating_sub(2));
    let room = width.saturating_sub(indent).max(1);
    let is_skill_list = label.starts_with("skills");
    let label = if is_skill_list && indent <= label.len() {
        "skills"
    } else {
        label
    };
    let label = ellipsis(label, indent.saturating_sub(1));
    let mut first = true;
    for line in value.lines() {
        for part in wrap(line, room) {
            let prefix = if first { label.as_str() } else { "" };
            let mut spans = vec![Span::styled(format!("{prefix:<indent$}"), theme::dim())];
            if is_skill_list {
                for word in part.split_inclusive(' ') {
                    let style = if word.starts_with(OPENED) {
                        theme::skill_opened()
                    } else {
                        style
                    };
                    spans.push(Span::styled(word.to_owned(), style));
                }
            } else {
                spans.push(Span::styled(part, style));
            }
            lines.push(Line::from(spans));
            first = false;
        }
    }
}

/// Prefer wrapping at a space. Split a single long token at the terminal's
/// own grapheme boundaries, including wide and combining characters.
pub(super) fn wrap(text: &str, width: usize) -> Vec<String> {
    if text_width(text) <= width {
        return vec![text.to_owned()];
    }
    let mut parts = Vec::new();
    let mut line = String::new();
    let mut used = 0;
    for word in text.split_whitespace() {
        let len = text_width(word);
        if used > 0 && used + 1 + len > width {
            parts.push(std::mem::take(&mut line));
            used = 0;
        }
        if used > 0 {
            line.push(' ');
            used += 1;
        }
        if len <= width {
            line.push_str(word);
            used += len;
        } else {
            for grapheme in Span::raw(word).styled_graphemes(Style::new()) {
                let size = text_width(grapheme.symbol);
                if used > 0 && used + size > width {
                    parts.push(std::mem::take(&mut line));
                    used = 0;
                }
                line.push_str(grapheme.symbol);
                used += size;
            }
        }
    }
    parts.push(line);
    parts
}
