//! Provides the drawing of the `super-code watch` screen from its plain values, to
//! support the terminal view so that the layout lives in one place and reads nothing.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph, Wrap};

use super::data::WatchData;
use super::nav::{Nav, Scroll};
use super::rows::draw_rows;
use super::view::{breadcrumb, counted, fit_crumbs, rail_text, text_width};
use super::{summary, theme};

/// The keys and what they do, for the `?` screen.
const KEYS: [(&str, &str); 14] = [
    (
        "↑ ↓  k j",
        "Select a row, or scroll if there are no child agents.",
    ),
    ("enter → l", "Open a job or agent."),
    ("esc ← h ⌫", "Back one level."),
    ("[ ]", "Scroll the summary up or down one line."),
    ("PgUp PgDn", "Scroll the summary one page."),
    ("home g", "Return to the job list."),
    ("?", "Show or hide this guide."),
    ("q  ctrl-c", "Quit."),
    (
        "Workflow",
        "Green = done, yellow = current, gray = pending.",
    ),
    ("●", "This row or an agent beneath it is working."),
    ("skills", "Assigned count. Open a run to see the names."),
    (
        "✓ on skill",
        "A tool call named a skill file. Some reads can go unseen.",
    ),
    (
        "≈",
        "Live token estimate, replaced by the final vendor total.",
    ),
    (
        "↻ ⇧ [role]",
        "Resumed run, effort increase, role given by the caller.",
    ),
];

/// `age_seconds` is the time since the data was last read.
pub fn draw(frame: &mut Frame, data: &WatchData, nav: &Nav, age_seconds: u64) -> Scroll {
    let [top, rail, body, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(frame.area());
    frame.render_widget(top_bar(data, nav, top.width), top);
    frame.render_widget(rail_bar(data, nav, rail.width), rail);
    let (rows_area, scroll) = summary::draw(frame, body, data, nav);
    draw_rows(frame, rows_area, data, nav);
    frame.render_widget(footer_bar(data, nav, age_seconds, footer.width), footer);
    if nav.is_help_shown {
        draw_help(frame, frame.area());
    }
    scroll
}

/// The badge, then the path from home to the node in view, the last part bright.
fn top_bar(data: &WatchData, nav: &Nav, width: u16) -> Line<'static> {
    let badge = if data.demo.is_some() {
        " ◆ DEMO  super-code watch "
    } else {
        " ◆ super-code watch "
    };
    let mut spans = vec![Span::styled(badge, theme::badge()), Span::raw("  ")];
    let room = usize::from(width).saturating_sub(text_width(badge) + 2);
    let crumbs = fit_crumbs(&breadcrumb(data, nav), room);
    let last = crumbs.len().saturating_sub(1);
    for (index, crumb) in crumbs.into_iter().enumerate() {
        if index > 0 {
            spans.push(Span::styled(" › ", theme::faint()));
        }
        let style = if index == last {
            theme::accent()
        } else {
            theme::dim()
        };
        spans.push(Span::styled(crumb, style));
    }
    Line::from(spans)
}

/// A store that cannot be read above all, since what shows may be old; then
/// an open halt, since no work goes on; else on the home screen the
/// counts of jobs and runs, and below it how deep the node in view is, then
/// the kinds from the top of its tree with the current one marked.
fn rail_bar(data: &WatchData, nav: &Nav, width: u16) -> Line<'static> {
    if let Some(problem) = &data.unreadable {
        return Line::styled(format!(" ■ STORE {problem}"), theme::halt());
    }
    if let Some(halt) = data.halts.first() {
        let more = match data.halts.len() {
            1 => String::new(),
            count => format!("  (+{} more)", count - 1),
        };
        return Line::styled(format!(" ■ HALT {halt}{more}"), theme::halt());
    }
    let Some(at) = nav.current() else {
        let running = data.running_count();
        let mut spans = vec![Span::styled(
            format!(
                " {}  ·  {}",
                counted(data.jobs.len(), "job", "jobs"),
                counted(data.runs.len(), "run", "runs"),
            ),
            theme::dim(),
        )];
        if running > 0 {
            spans.push(Span::styled(
                format!("  ·  ● {running} at work"),
                theme::live(true).1,
            ));
        }
        return Line::from(spans);
    };
    let rail = rail_text(data, nav);
    let pieces: Vec<String> = rail.split(" › ").map(str::to_owned).collect();
    let level = format!(" level {} of {}   ", pieces.len(), data.tree_depth(at));
    let pieces = fit_crumbs(&pieces, usize::from(width).saturating_sub(level.len()));
    let mut spans = vec![Span::styled(level, theme::dim())];
    for (index, piece) in pieces.iter().enumerate() {
        if index > 0 {
            spans.push(Span::styled(" › ", theme::faint()));
        }
        let style = if piece.starts_with('[') {
            theme::kind(data.kind(at)).add_modifier(Modifier::REVERSED)
        } else {
            theme::faint()
        };
        spans.push(Span::styled(piece.clone(), style));
    }
    Line::from(spans)
}

/// Keep the key labels on a typical terminal, adding the full path and
/// refresh age when they fit. A tiny terminal keeps the keys alone.
fn footer_bar(data: &WatchData, nav: &Nav, age_seconds: u64, width: u16) -> Line<'static> {
    let mut keys = Vec::new();
    if data.demo.is_some() {
        keys.push(("p/n", "stage"));
    }
    if nav.selected_node().is_some() {
        keys.extend([("↑↓", "move"), ("enter", "open")]);
    } else if nav.current().is_some() {
        keys.push(("↑↓", "scroll"));
    }
    if nav.current().is_some() {
        keys.extend([("esc", "back"), ("g", "home")]);
    }
    keys.extend([("?", "keys"), ("q", "quit")]);
    let age = format!("read {age_seconds}s ago");
    let full = format!("store {}  ·  {age}", data.store);
    let keys_line = |labels: bool| {
        let mut line = Line::from(" ");
        for (key, label) in &keys {
            line.push_span(Span::styled(*key, theme::key()));
            if labels {
                line.push_span(Span::styled(format!(" {label}   "), theme::dim()));
            } else {
                line.push_span(" ");
            }
        }
        line
    };
    let width = usize::from(width);
    let mut line = keys_line(true);
    if line.width() > width {
        return keys_line(false);
    }
    if data.demo.is_some() {
        return line;
    }
    for source in [full, age] {
        if line.width() + text_width(&source) <= width {
            line.push_span(Span::styled(source, theme::dim()));
            break;
        }
    }
    line
}

/// A rounded panel with `title`, as every panel of the screen has.
pub fn panel(title: Line<'_>) -> Block<'_> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(theme::border())
        .title(title)
        .padding(Padding::horizontal(1))
}

fn draw_help(frame: &mut Frame, area: Rect) {
    let width = area.width.min(76);
    let lines: Vec<Line> = KEYS
        .iter()
        .map(|(key, what)| {
            Line::from(vec![
                Span::styled(format!("{key:<12}"), theme::key()),
                Span::raw(*what),
            ])
        })
        .collect();
    // The borders and the padding take four columns and two lines; a line
    // wider than the rest wraps onto as many lines as it needs.
    let inner = usize::from(width.saturating_sub(4)).max(1);
    let text_height: usize = lines
        .iter()
        .map(|line| line.width().div_ceil(inner).max(1))
        .sum();
    let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
    let height = area.height.min(
        u16::try_from(text_height)
            .unwrap_or(u16::MAX)
            .saturating_add(2),
    );
    let [_, middle, _] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(height),
        Constraint::Fill(1),
    ])
    .areas(area);
    let [_, popup, _] = Layout::horizontal([
        Constraint::Fill(1),
        Constraint::Length(width),
        Constraint::Fill(1),
    ])
    .areas(middle);
    let title = Line::from(vec![
        Span::raw(" "),
        Span::styled("keys", theme::accent()),
        Span::raw(" "),
    ]);
    frame.render_widget(Clear, popup);
    frame.render_widget(paragraph.block(panel(title)), popup);
}
