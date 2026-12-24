//! Provides the rows panel of `super-code watch`, as many columns as the width holds,
//! to support any terminal so that a narrow one still shows state, tokens and each pattern.

use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Cell, HighlightSpacing, Paragraph, Row, Table, TableState, Wrap};

use super::data::WatchData;
use super::nav::{Kind, Nav, Node};
use super::panel;
use super::theme;
use super::view::{NO_RUN, RowText, ellipsis, model_of, short_model, text_width, tree_guide};

/// A column of the rows table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Column {
    Name,
    State,
    Skills,
    Model,
    Time,
    Tokens,
    Spend,
    Hit,
    Detail,
}

impl Column {
    fn header(self) -> &'static str {
        match self {
            Column::Name => "name",
            Column::State => "state",
            Column::Skills => "skills",
            Column::Model => "model",
            Column::Time => "time",
            Column::Tokens => "tokens",
            Column::Spend => "spend",
            Column::Hit => "hit",
            Column::Detail => "detail",
        }
    }
}

const COLUMN_SPACING: u16 = 1;
/// The name grows from the least to the most it wants before the detail gets room.
const NAME_MOST: u16 = 48;
const DETAIL_LEAST: u16 = 12;

/// Reserve room for the state and the assigned count first. Keep a usable
/// name on narrow screens and leave space for the pattern on wider ones.
fn columns(inner: u16, home: bool, model_width: u16) -> Vec<(Column, u16)> {
    let mut kept = Vec::new();
    let mut room = inner;
    if inner >= 27 {
        kept.push((Column::Skills, 6));
        room -= 6 + COLUMN_SPACING;
    }
    let state = room.saturating_sub(8).clamp(1, 13);
    kept.push((Column::State, state));
    room = room.saturating_sub(state + COLUMN_SPACING);
    let name_min = if inner >= 64 { 25 } else { 20 };
    let tokens_width = 7;
    let model_room = room.saturating_sub(name_min + tokens_width + 2 * COLUMN_SPACING);
    for (column, width) in [
        (Column::Tokens, tokens_width),
        (Column::Model, model_width.min(model_room).max(12)),
        (Column::Time, if home { 11 } else { 6 }),
        (Column::Spend, 8),
        (Column::Hit, 4),
    ] {
        let needs = width + COLUMN_SPACING;
        if room >= name_min + needs {
            kept.push((column, width));
            room -= needs;
        }
    }
    let name = if home {
        NAME_MOST
    } else {
        room.saturating_sub(23).clamp(30, NAME_MOST)
    };
    if room >= name + DETAIL_LEAST + COLUMN_SPACING {
        kept.push((Column::Detail, room - name - COLUMN_SPACING));
        room = name;
    }
    kept.push((Column::Name, room));
    let order = [
        Column::Name,
        Column::State,
        Column::Skills,
        Column::Model,
        Column::Time,
        Column::Tokens,
        Column::Spend,
        Column::Hit,
        Column::Detail,
    ];
    order
        .into_iter()
        .filter_map(|column| kept.iter().find(|(kept, _)| *kept == column).copied())
        .collect()
}

fn state_span(row: &RowText) -> Span<'static> {
    let (glyph, style) = match row.kind {
        Kind::Master | Kind::Job | Kind::Lead => theme::job_status(&row.state),
        _ => theme::run_status(&row.state),
    };
    let state = super::view::state_label(&row.state);
    Span::styled(format!("{glyph} {state}"), style)
}

/// The style of plain text on a row: bright when the row is selected.
fn plain(is_selected: bool) -> Style {
    if is_selected {
        theme::selected_text()
    } else {
        Style::new()
    }
}

/// The kind of an orchestrator whose pattern would not fit after its name.
const SHORT_ORCHESTRATOR: &str = "orch";

/// The fewest columns a label keeps when the pattern after it needs room.
const LABEL_LEAST: usize = 8;

/// The word in front of an orchestrator's pattern in its row.
const PATTERN_WORD: &str = " pattern ";

/// The name and, for an orchestrator, its pattern after it with the word
/// `pattern` in front, in `room` columns: the label, the word and the value.
/// The label gives way first, down to [`LABEL_LEAST`], then the value.
fn name_and_pattern(name: &str, pattern: Option<&str>, room: usize) -> (String, String, String) {
    let Some(pattern) = pattern else {
        return (ellipsis(name, room), String::new(), String::new());
    };
    let separator = if room < text_width(name) + text_width(PATTERN_WORD) + text_width(pattern) {
        " · "
    } else {
        PATTERN_WORD
    };
    let wants = text_width(separator) + text_width(pattern);
    let label_room = room
        .saturating_sub(wants)
        .max(LABEL_LEAST.min(text_width(name)))
        .min(room);
    let label = ellipsis(name, label_room);
    let value_room = room.saturating_sub(text_width(&label) + text_width(separator));
    match value_room > 2 {
        true => (label, separator.to_owned(), ellipsis(pattern, value_room)),
        false => (label, String::new(), String::new()),
    }
}

/// The name cell: the live mark, the guide, the kind, the name and an
/// orchestrator's pattern, cut to `width`.
fn name_cell(text: &RowText, guide: String, width: u16, is_selected: bool) -> Line<'static> {
    let (mark, mark_style) = theme::live(text.is_live);
    let room = usize::from(width).saturating_sub(2);
    // Shorten the guide on deep trees, leaving eight columns for the name.
    let guide = if text_width(&guide) + LABEL_LEAST > room {
        if room >= 11 {
            "…  ".to_owned()
        } else {
            String::new()
        }
    } else {
        guide
    };
    let room = room.saturating_sub(text_width(&guide));
    let mut kind = text.word.unwrap_or_else(|| text.kind.name());
    if let Some(pattern) = &text.pattern {
        let wants = text_width(PATTERN_WORD)
            + text_width(pattern)
            + LABEL_LEAST.min(text_width(&text.name));
        if room < kind.len() + 1 + wants {
            kind = SHORT_ORCHESTRATOR;
        }
    }
    let kind = if room < kind.len() + 5 && !matches!(text.kind, Kind::Job | Kind::Lead) {
        String::new()
    } else {
        format!("{kind} ")
    };
    let room = room.saturating_sub(kind.len());
    let (name, word, pattern) = name_and_pattern(&text.name, text.pattern.as_deref(), room);
    Line::from(vec![
        Span::styled(format!("{mark} "), mark_style),
        Span::styled(guide, theme::faint()),
        Span::styled(kind, theme::kind(text.kind)),
        Span::styled(name, plain(is_selected)),
        Span::styled(word, theme::dim()),
        Span::styled(pattern, theme::pattern()),
    ])
}

fn cell(
    column: Column,
    width: u16,
    text: &RowText,
    guide: &str,
    is_selected: bool,
) -> Cell<'static> {
    let fit = |value: &str| ellipsis(value, usize::from(width));
    match column {
        Column::Name => Cell::from(name_cell(text, guide.to_owned(), width, is_selected)),
        Column::State => Cell::from(state_span(text)),
        Column::Skills => {
            let style = if text.skill_count.is_some_and(|n| n > 0) {
                theme::accent()
            } else {
                theme::dim()
            };
            Cell::from(
                Line::styled(
                    text.skill_count
                        .map_or_else(|| "–".into(), |n| n.to_string()),
                    style,
                )
                .centered(),
            )
        }
        Column::Model => Cell::from(Span::styled(fit(&text.model), theme::model(&text.model))),
        Column::Time => Cell::from(Span::styled(fit(&text.time), theme::dim())),
        Column::Tokens => Cell::from(Span::styled(fit(&text.tokens), plain(is_selected))),
        Column::Spend => Cell::from(Span::styled(fit(&text.spend), plain(is_selected))),
        Column::Hit => Cell::from(Span::styled(fit(&text.hit), plain(is_selected))),
        Column::Detail => Cell::from(Span::styled(fit(&text.detail), plain(is_selected))),
    }
}

/// What a screen with no row says instead.
fn empty_note(data: &WatchData, nav: &Nav) -> &'static str {
    if nav.filter.active() {
        return "No matches. Press Esc to clear filters.";
    }
    if data.runs.is_empty() {
        NO_RUN
    } else {
        "Nothing to show."
    }
}

pub(super) fn draw_rows(frame: &mut Frame, area: Rect, data: &WatchData, nav: &Nav) {
    let rows = &nav.rows;
    let framed = area.height >= 5;
    let title = match nav.current() {
        None if !data.activity.members.is_empty() || !data.activity.empty_masters.is_empty() => {
            "Masters, jobs and runs"
        }
        None => "Jobs and runs",
        Some(Node::Master(_)) => "Jobs",
        _ => "Agents",
    };
    let mut heading = Line::styled(format!(" {title} "), theme::accent());
    if nav.filter.live {
        heading.push_span(Span::styled(" Open only ", theme::accent()));
    }
    if !nav.filter.query.is_empty() {
        let room = usize::from(area.width).saturating_sub(heading.width() + 14);
        heading.push_span(Span::styled(
            format!(" /{} ", ellipsis(&nav.filter.query, room)),
            theme::header(),
        ));
    }
    let mut block = panel(heading).border_style(theme::id());
    if rows.is_empty() {
        let paragraph = Paragraph::new(empty_note(data, nav))
            .style(theme::dim().add_modifier(Modifier::ITALIC))
            .centered()
            .wrap(Wrap { trim: true });
        frame.render_widget(
            if framed {
                paragraph.block(block)
            } else {
                paragraph
            },
            area,
        );
        return;
    }
    let selected = nav.index();
    let room = usize::from(if framed { area.height - 3 } else { area.height }).max(1);
    if rows.len() > 1 {
        block = block.title_top(
            Line::styled(format!(" {} / {} ", selected + 1, rows.len()), theme::id())
                .right_aligned(),
        );
    }
    let hint_width = usize::from(area.width.saturating_sub(4));
    let preview_key = if nav.current().is_some() && hint_width >= 36 {
        if nav.preview {
            " Space close preview "
        } else {
            " Space preview "
        }
    } else {
        ""
    };
    if !preview_key.is_empty() {
        block = block.title_bottom(Line::styled(preview_key, theme::key()).right_aligned());
    }
    if let Node::Run(id) = rows[selected].node
        && let Some(run) = data.current(id)
    {
        let hint = format!(" {} ", data.run_hint(run));
        block = block.title_bottom(Line::styled(
            ellipsis(&hint, hint_width.saturating_sub(preview_key.len())),
            theme::id(),
        ));
    }
    // Keep model variants distinct where the width allows, giving up
    // less important columns before cutting off the model name.
    let model_width = rows
        .iter()
        .filter_map(|row| match &row.node {
            Node::Master(_) => None,
            Node::Run(id) => data.current(*id).map(model_of),
            Node::Job(id) | Node::Lead(id) => data.lead(id)?.model.as_deref(),
        })
        .map(|model| text_width(short_model(model)))
        .max()
        .unwrap_or(0)
        .min(18) as u16;
    // Two borders, two of padding and the selection mark.
    let columns = columns(
        area.width.saturating_sub(if framed { 6 } else { 2 }),
        matches!(nav.current(), None | Some(Node::Master(_))),
        model_width,
    );
    let show_detail = columns.iter().any(|(column, _)| *column == Column::Detail);
    let depths: Vec<usize> = rows.iter().map(|row| row.indent).collect();
    // Keep context on both sides of the cursor. Only format visible rows.
    let start = selected
        .saturating_sub(room / 2)
        .min(rows.len().saturating_sub(room));
    let table_rows: Vec<Row> = rows
        .iter()
        .enumerate()
        .skip(start)
        .take(room)
        .filter_map(|(index, row)| {
            let guide = tree_guide(&depths, index);
            let mut text = data.row_text(&row.node)?;
            if !show_detail && matches!(text.kind, Kind::Master | Kind::Job) && text.detail != "-" {
                text.name.push_str(&format!(" · {}", text.detail));
            }
            let is_selected = selected == index;
            let cells = columns
                .iter()
                .map(|(column, width)| cell(*column, *width, &text, &guide, is_selected));
            Some(Row::new(cells.collect::<Vec<_>>()))
        })
        .collect();
    let widths: Vec<Constraint> = columns
        .iter()
        .map(|(_, width)| Constraint::Length(*width))
        .collect();
    let mut table = Table::new(table_rows, widths)
        .column_spacing(COLUMN_SPACING)
        .row_highlight_style(theme::selected_row())
        .highlight_symbol(Text::from(Span::styled("▌ ", theme::accent())))
        .highlight_spacing(HighlightSpacing::Always);
    if framed {
        let header = columns.iter().map(|(column, _)| column.header());
        table = table
            .header(Row::new(header).style(theme::header()))
            .block(block);
    }
    let mut table_state = TableState::default().with_selected(Some(selected - start));
    frame.render_stateful_widget(table, area, &mut table_state);
}
