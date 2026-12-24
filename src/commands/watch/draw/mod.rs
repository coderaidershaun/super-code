//! Provides the watch layout and help, to support keyboard navigation so that
//! the visible actions and the current location follow the reader.

mod facts;
mod master;
mod readable;
mod reports;
mod rows;
mod summary;
mod theme;
pub(super) mod view;
pub(super) mod workflow;

use super::{data, nav};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Padding, Paragraph};

use self::rows::draw_rows;
use self::view::{breadcrumb, counted, ellipsis, fit_crumbs, text_width};
use super::data::WatchData;
use super::nav::{Nav, Node, Scroll};

pub(super) fn draw(frame: &mut Frame, data: &WatchData, nav: &mut Nav, age: u64) {
    let area = frame.area();
    if let Some(scroll) = &mut nav.help {
        draw_help(frame, area, scroll, data);
        return;
    }
    let alert = data.unreadable.is_some() || !data.halts.is_empty();
    let [top, rail, body, footer] = Layout::vertical([
        Constraint::Length(u16::from(area.height >= 5)),
        Constraint::Length(u16::from(area.height >= 7 || alert && area.height > 2)),
        Constraint::Min(1),
        Constraint::Length(u16::from(area.height >= 3)),
    ])
    .areas(area);
    let width = usize::from(area.width);
    frame.render_widget(top_bar(data, nav, width, age), top);
    let (list, scroll) = summary::draw(frame, body, data, nav);
    nav.scroll = scroll;
    frame.render_widget(rail_bar(data, nav, width), rail);
    if let Some(list) = list {
        draw_rows(frame, list, data, nav);
    }
    frame.render_widget(footer_bar(nav, width), footer);
}

/// Right align a secondary label only when it fits alongside the first.
fn with_end(mut start: Line<'static>, end: Span<'static>, width: usize) -> Line<'static> {
    if let Some(gap) = width.checked_sub(start.width() + end.width() + 1)
        && gap > 0
    {
        start.push_span(" ".repeat(gap));
        start.push_span(end);
    }
    start
}

fn top_bar(data: &WatchData, nav: &Nav, width: usize, age: u64) -> Line<'static> {
    let badge = if width < 64 {
        " watch "
    } else {
        " ◆ super-code watch "
    };
    let source = match (data.demo, &data.unreadable) {
        (Some(_), _) if width < 48 => Span::styled("DEMO", theme::header()),
        (Some(_), _) => Span::styled("DEMO   p/n stage", theme::header()),
        (_, Some(_)) => Span::styled("retrying", theme::halt()),
        _ => Span::styled(format!("read {age}s ago"), theme::dim()),
    };
    let mut line = Line::from(vec![Span::styled(badge, theme::badge()), Span::raw("  ")]);
    let room = width.saturating_sub(line.width() + source.width() + 2);
    let crumbs = fit_crumbs(&breadcrumb(data, nav), room);
    for (i, crumb) in crumbs.iter().enumerate() {
        if i != 0 {
            line.push_span(Span::styled(" › ", theme::dim()));
        }
        let style = if i + 1 == crumbs.len() {
            theme::accent()
        } else {
            theme::dim()
        };
        line.push_span(Span::styled(crumb.clone(), style));
    }
    if summary::compact(nav)
        && let Some(Node::Job(id)) = nav.current()
        && let Some(name) = data.job(id).and_then(|job| job.request.as_deref())
    {
        let free = width.saturating_sub(line.width() + source.width() + 5);
        if free >= 8 {
            line.push_span(Span::styled(" · ", theme::dim()));
            line.push_span(ellipsis(name, free));
        }
    }
    with_end(line, source, width)
}

fn rail_bar(data: &WatchData, nav: &Nav, width: usize) -> Line<'static> {
    if let Some(problem) = &data.unreadable {
        return Line::styled(
            ellipsis(&format!(" ■ STORE {problem}"), width),
            theme::halt(),
        );
    }
    if let Some(halt) = data.halts.first() {
        let more = match data.halts.len() {
            1 => String::new(),
            count => format!(" (+{} more)", count - 1),
        };
        return Line::styled(
            ellipsis(&format!(" ■ HALT {halt}{more}"), width),
            theme::halt(),
        );
    }
    let mut line = if summary::compact(nav)
        && let Some(Node::Job(id)) = nav.current()
        && let Some(job) = data.job(id)
    {
        let state = workflow::state(job);
        let (mark, style) = theme::job_status(state);
        Line::styled(format!("  {mark} {}", view::state_label(state)), style)
    } else if let Some(at) = nav.current() {
        Line::styled(
            format!(" Level {} of {}", nav.at.len(), data.tree_depth(at)),
            theme::dim(),
        )
    } else {
        Line::styled(
            format!(
                " {}  ·  {}{}",
                counted(data.jobs.len(), "job", "jobs"),
                counted(data.runs.len(), "run", "runs"),
                if data.usage.is_empty() { "" } else { " shown" },
            ),
            theme::dim(),
        )
    };
    let scope = nav
        .at
        .iter()
        .rev()
        .find(|node| matches!(node, Node::Master(_) | Node::Job(_)));
    let mut counts = std::collections::HashMap::new();
    for run in data.agents(nav.current()) {
        let status = if data.activity.retries.contains_key(&run.run) {
            "retried"
        } else {
            data.run_state(run)
        };
        *counts.entry(status).or_insert(0usize) += 1;
    }
    if matches!(nav.current(), Some(Node::Job(_))) && !counts.contains_key("running") {
        line.push_span(Span::styled("  ·  0 at work", theme::dim()));
    }
    for state in [
        "running",
        "wrapping_up",
        "pausing",
        "stopping",
        "orphaned",
        "paused",
        "halted",
        "failed",
        "retried",
    ] {
        if let Some(count) = counts.get(state) {
            let (mark, style) = theme::activity_mark(state);
            let label = if state == "running" {
                "live"
            } else {
                view::state_label(state)
            };
            line.push_span(Span::styled(format!("  ·  {mark} {count} {label}"), style));
        }
    }
    if summary::compact(nav) {
        let scroll = nav.scroll;
        let hint = if scroll.offset > 0 {
            format!("[ ] {}/{}   Tab details", scroll.offset + 1, scroll.total)
        } else if scroll.total > scroll.room && width >= line.width() + 26 {
            "[ ] scroll   Tab details".to_owned()
        } else {
            "Tab details".to_owned()
        };
        return with_end(line, Span::styled(hint, theme::key()), width);
    }
    if let Some(Node::Job(id)) = scope
        && nav.at.len() > 1
    {
        return with_end(line, Span::styled(format!("Job {id}"), theme::id()), width);
    }
    if data.demo.is_some() {
        return with_end(line, Span::styled("Offline example", theme::dim()), width);
    }
    with_end(
        line,
        Span::styled(format!("store {}", data.store), theme::dim()),
        width,
    )
}

/// Prefer a few labelled shortcuts to a long string of anonymous keys.
fn footer_bar(nav: &Nav, width: usize) -> Line<'static> {
    if nav.editing() {
        let hint = if width >= 55 {
            "↑↓ move   Enter apply   Esc clear"
        } else if width >= 37 {
            "Enter apply   Esc clear"
        } else {
            "Esc clear"
        };
        let room = width.saturating_sub(text_width(hint) + 6);
        let value = &nav.filter.query;
        let mut overflow = text_width(value).saturating_sub(room);
        let mut start = 0;
        for cluster in Span::raw(value).styled_graphemes(theme::key()) {
            if overflow == 0 {
                break;
            }
            overflow = overflow.saturating_sub(text_width(cluster.symbol));
            start += cluster.symbol.len();
        }
        return with_end(
            Line::from(vec![
                Span::styled(" / ", theme::key()),
                Span::raw(value[start..].to_owned()),
                Span::styled("▏", theme::accent()),
            ]),
            Span::styled(hint, theme::dim()),
            width,
        );
    }
    let mut keys = Vec::new();
    let summary = nav.expanded || !nav.has_list();
    let selected = nav.selected_node().is_some();
    let compact = width < 60;
    let narrow = width < 48;
    if !compact && (summary || selected) {
        keys.push(("↑↓", if summary { "scroll" } else { "move" }));
    }
    if !summary && selected {
        keys.push((if narrow { "↵" } else { "Enter" }, "open"));
    }
    if nav.expanded {
        keys.push(("Tab", "restore"));
    } else {
        if nav.filter.active() {
            keys.push(("Esc", "clear"));
        } else if nav.preview {
            keys.push(("Esc", "summary"));
        } else if nav.current().is_some() {
            keys.push(("Esc", "back"));
        }
        if nav.has_list() {
            if nav.summary_node().is_some() && !summary::compact(nav) {
                keys.push(("Tab", "details"));
            }
            keys.extend([
                (
                    "a",
                    if nav.filter.live {
                        "show all"
                    } else {
                        "open only"
                    },
                ),
                ("/", "find"),
            ]);
        }
        if nav.current().is_some() {
            keys.push(("g", "home"));
        }
    }
    let mut line = Line::from(" ");
    if compact && (summary || selected) {
        line.push_span(Span::styled("↑↓ ", theme::key()));
    }
    let end = if narrow {
        "? q"
    } else if compact {
        "? help  q"
    } else {
        "? help  q quit"
    };
    for (key, label) in keys {
        let hint = format!(" {label}  ");
        if line.width() + text_width(key) + hint.len() + end.len() + 2 <= width {
            line.push_span(Span::styled(key, theme::key()));
            line.push_span(Span::styled(hint, theme::dim()));
        }
    }
    with_end(line, Span::styled(end, theme::key()), width)
}

pub(super) fn panel(title: Line<'_>) -> Block<'_> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(theme::border())
        .title(title)
        .padding(Padding::horizontal(1))
}

const KEYS: &[(&str, &str)] = &[
    ("Browse", ""),
    (
        "↑ ↓   k j",
        "Select a row. Scroll on a leaf or in expanded view.",
    ),
    ("Enter → l", "Open the selected master, job or agent."),
    (
        "Esc ← h ⌫",
        "Clear filters, close a view or return to the previous list.",
    ),
    ("g   Home", "Return to all jobs and runs."),
    (
        "^   G",
        "Jump to the first or last row. End also jumps to the last.",
    ),
    (
        "/",
        "Find a name, model, state, skill or #run in this list.",
    ),
    ("", "↑↓ selects a match. Enter applies. Esc cancels."),
    ("a", "Show open agents, locked jobs and their parents."),
    (
        "Space",
        "Preview each agent as you move. Press again to stop.",
    ),
    ("Tab", "Expand or restore the summary."),
    (
        "[ ]",
        "Scroll the summary one line. PgUp and PgDn turn pages.",
    ),
    ("?   Esc", "Close this guide."),
    ("q   Ctrl-C", "Quit watch. Running agents continue."),
    ("Reading the screen", ""),
    (
        "✓ ▶ ○ ■",
        "Workflow steps are done, current, pending or paused.",
    ),
    ("●", "Working now. Counts cover the open branch."),
    (
        "report",
        "Latest message on the border. Open for recent reports.",
    ),
    (
        "paused",
        "Waiting for recovery. Retried attempts keep their outcome.",
    ),
    ("halted", "Stopped by a workflow halt."),
    ("◇", "Next or waiting. Wrapping up means work was recorded"),
    ("", "but an agent has yet to exit."),
    (
        "locked",
        "A workflow holds the folder without a live agent.",
    ),
    (
        "skills",
        "Assigned count. Open an agent for names. A ✓ marks a",
    ),
    (
        "",
        "skill file seen in a tool call. Some reads can go unseen.",
    ),
    (
        "inline",
        "The agent received these skills in its instructions.",
    ),
    ("≈   ≥", "Estimated tokens or a lower bound on spending."),
    ("hit", "Share of prompt tokens read from cache."),
    ("↻ ⇧ [role]", "Resumed run, effort increase, assigned role."),
];

fn draw_help(frame: &mut Frame, area: Rect, scroll: &mut Scroll, data: &WatchData) {
    let width = area.width.min(78);
    let inner = usize::from(width.saturating_sub(4)).max(1);
    let indent = if inner >= 32 { 13 } else { 0 };
    let mut lines = Vec::new();
    for &(key, text) in KEYS {
        if text.is_empty() {
            lines.push(Line::styled(key, theme::header()));
            continue;
        }
        if indent == 0 && !key.is_empty() {
            lines.push(Line::styled(key, theme::key()));
        }
        for (index, part) in summary::wrap(text, inner - indent).into_iter().enumerate() {
            let key = if index == 0 && indent > 0 { key } else { "" };
            lines.push(Line::from(vec![
                Span::styled(format!("{key:<indent$}"), theme::key()),
                Span::raw(part),
            ]));
        }
    }
    let source = if data.demo.is_some() {
        "Demo    p/n changes stage without using a store or vendor."
    } else {
        &data.store
    };
    lines.extend(
        summary::wrap(source, inner)
            .into_iter()
            .map(|part| Line::styled(part, theme::dim())),
    );
    let height = area
        .height
        .min(u16::try_from(lines.len() + 2).unwrap_or(u16::MAX));
    let popup = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    *scroll = scroll.resized(lines.len(), usize::from(height.saturating_sub(2)));
    let mut block = panel(Line::styled(" Watch help ", theme::accent()));
    if scroll.total > scroll.room {
        block = block.title_bottom(Line::styled(" ↑↓ scroll · Esc close ", theme::key()));
    }

    let visible = lines
        .into_iter()
        .skip(scroll.offset)
        .take(scroll.room)
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(visible).block(block), popup);
}
