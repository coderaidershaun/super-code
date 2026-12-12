//! Provides the scrollable summary, to support drilling into an agent so that
//! its assignments stay easy to find and every recorded detail is reachable.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::data::WatchData;
use super::draw::panel;
use super::facts::{DECISIONS, DETAILS, USAGE};
use super::nav::{Nav, Node, Scroll};
use super::view::{OPENED, ellipsis, text_width};
use super::{readable, theme, workflow};

/// A steady height keeps the selected agent in view as live facts change.
/// Even on a short screen leave space for the table header and one agent.
const SUMMARY_LINES: u16 = 10;
const MIN_TABLE: u16 = 4;

/// Draw the summary and return the remaining area and updated scroll bounds.
pub(super) fn draw(frame: &mut Frame, body: Rect, data: &WatchData, nav: &Nav) -> (Rect, Scroll) {
    let Some(node) = nav.summary_node() else {
        return (body, Scroll::default());
    };
    let width = body.width.saturating_sub(4);
    if width == 0 || body.height < MIN_TABLE + 3 {
        return (body, Scroll::default());
    }
    let preview = nav.current().is_none();
    let (title, full_name) = title(data, node, usize::from(width));
    let lines = lines(data, node, width, preview, full_name);
    let wanted = if matches!(node, Node::Job(_)) {
        // On an 80×24 terminal keep the live worker visible below the
        // workflow. A single-column workflow needs the full ten rows.
        let cap = if width >= 76 && body.height < 24 {
            8
        } else {
            SUMMARY_LINES
        };
        u16::try_from(lines.len()).unwrap_or(u16::MAX).min(cap)
    } else {
        SUMMARY_LINES
    };
    let height = (wanted + 2).min(body.height.saturating_sub(MIN_TABLE));
    let [area, rows] =
        Layout::vertical([Constraint::Length(height), Constraint::Min(0)]).areas(body);
    let scroll = nav.scroll.resized(lines.len(), usize::from(height - 2));
    let mut block = panel(title);
    if scroll.total > scroll.room {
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

/// A job's request or an agent's label occupies the border, keeping the
/// status, model and assigned skills together at the top of the body.
fn title(data: &WatchData, node: &Node, width: usize) -> (Line<'static>, bool) {
    let kind = data.kind(node);
    let (number, name) = match node {
        Node::Lead(id) => (format!("of job {id}"), None),
        Node::Job(id) => (
            id.clone(),
            data.job(id).and_then(|job| job.request.as_deref()),
        ),
        Node::Run(id) => (
            format!("#{id}"),
            data.run(*id)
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
    preview: bool,
    full_name: bool,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let run = match node {
        Node::Run(id) => data.run(*id),
        Node::Job(_) | Node::Lead(_) => None,
    };
    for (label, value) in data.facts(node) {
        let (label, value, style) = match label {
            DECISIONS | USAGE | DETAILS => {
                lines.push(Line::styled(label, theme::header()));
                continue;
            }
            "status" => {
                let value = match node {
                    Node::Job(id) => data.job(id).map(workflow::state).unwrap_or(&value),
                    _ => &value,
                };
                let (mark, style) = match run {
                    Some(run) => theme::run_status(&run.status),
                    None => theme::job_status(value),
                };
                let status = match value {
                    "ready" => "ready for delivery",
                    other => other,
                };
                (label, format!("{mark} {status}"), style)
            }
            "request" if full_name => continue,
            "assigned" => {
                let count = match node {
                    Node::Job(id) | Node::Lead(id) => {
                        data.lead_skills(id).map_or(0, <[String]>::len)
                    }
                    Node::Run(_) => run.map_or(0, |run| run.skills.len()),
                };
                let label = format!("skills ({count})");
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
            "answer" => {
                let text = run.map_or_else(|| value.clone(), |run| readable::answer(run, &value));
                (label, text, Style::new())
            }
            "reply preview" => (label, readable::preview(&value), Style::new()),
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
            lines.extend(workflow::job_lines(data, id, width));
            if preview {
                break;
            }
        }
    }
    lines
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
fn wrap(text: &str, width: usize) -> Vec<String> {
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
