//! Provides the rows panel of `super-code watch`, as many columns as the width holds,
//! to support any terminal so that a narrow one still shows state, tokens and each pattern.

use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::Widget;
use ratatui::widgets::{Cell, HighlightSpacing, Paragraph, Row, Table, TableState, Wrap};

use super::data::WatchData;
use super::draw::panel;
use super::nav::{Kind, Nav};
use super::theme;
use super::view::{NO_RUN, OPENED, RowText, ellipsis, text_width, tree_guides};

/// A column of the rows table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Column {
    Name,
    State,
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
const NAME_LEAST: u16 = 22;
const NAME_MOST: u16 = 48;
const DETAIL_LEAST: u16 = 12;

/// The columns that fit in `inner` cells, with the width of each, in the order
/// shown. The name and the state always show; the others give way in the
/// order detail, hit, time, model, spend, tokens as the terminal narrows.
fn columns(inner: u16) -> Vec<(Column, u16)> {
    let fixed = [
        (Column::State, 11),
        (Column::Tokens, 7),
        (Column::Spend, 8),
        (Column::Model, 12),
        (Column::Time, 11),
        (Column::Hit, 4),
    ];
    let mut kept = Vec::new();
    let mut used = NAME_LEAST;
    for (column, width) in fixed {
        let needs = width + COLUMN_SPACING;
        if used + needs <= inner || column == Column::State {
            kept.push((column, width));
            used += needs;
        }
    }
    let mut room = inner.saturating_sub(used);
    let name_growth = room.min(NAME_MOST - NAME_LEAST);
    room -= name_growth;
    let mut name = NAME_LEAST + name_growth;
    if room >= DETAIL_LEAST + COLUMN_SPACING {
        kept.push((Column::Detail, room - COLUMN_SPACING));
    } else {
        name += room;
    }
    kept.push((Column::Name, name));
    let order = [
        Column::Name,
        Column::State,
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
        Kind::Job => theme::job_status(&row.state),
        _ => theme::run_status(&row.state),
    };
    Span::styled(format!("{glyph} {}", row.state), style)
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
    let wants = text_width(PATTERN_WORD) + text_width(pattern);
    let label_room = room
        .saturating_sub(wants)
        .max(LABEL_LEAST.min(text_width(name)))
        .min(room);
    let label = ellipsis(name, label_room);
    let value_room = room.saturating_sub(text_width(&label) + text_width(PATTERN_WORD));
    match value_room > 2 {
        true => (
            label,
            PATTERN_WORD.to_owned(),
            ellipsis(pattern, value_room),
        ),
        false => (label, String::new(), String::new()),
    }
}

/// The name cell: the live mark, the guide, the kind, the name and an
/// orchestrator's pattern, cut to `width`.
fn name_cell(text: &RowText, guide: String, width: u16, is_selected: bool) -> Line<'static> {
    let (mark, mark_style) = theme::live(text.is_live);
    let room_after = |kind: &str| {
        usize::from(width)
            .saturating_sub(text_width(mark) + 1 + text_width(&guide) + kind.len() + 1)
    };
    let mut kind = text.word.unwrap_or_else(|| text.kind.name());
    // A narrow name column keeps the pattern whole by shortening the kind.
    if let Some(pattern) = &text.pattern {
        let wants = text_width(PATTERN_WORD)
            + text_width(pattern)
            + LABEL_LEAST.min(text_width(&text.name));
        if room_after(kind) < wants {
            kind = SHORT_ORCHESTRATOR;
        }
    }
    let room = room_after(kind);
    let (name, word, pattern) = name_and_pattern(&text.name, text.pattern.as_deref(), room);
    Line::from(vec![
        Span::styled(format!("{mark} "), mark_style),
        Span::styled(guide, theme::faint()),
        Span::styled(format!("{kind} "), theme::kind(text.kind)),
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
        Column::Model => Cell::from(Span::styled(fit(&text.model), theme::model(&text.model))),
        Column::Time => Cell::from(Span::styled(fit(&text.time), theme::dim())),
        Column::Tokens => Cell::from(Span::styled(fit(&text.tokens), plain(is_selected))),
        Column::Spend => Cell::from(Span::styled(fit(&text.spend), plain(is_selected))),
        Column::Hit => Cell::from(Span::styled(fit(&text.hit), plain(is_selected))),
        Column::Detail => Cell::from(Span::styled(fit(&text.detail), plain(is_selected))),
    }
}

/// The word in front of a run's skills, on the line under its row.
const SKILLS_WORD: &str = "skills ";
const SKILLS_GAP: &str = "  ";

/// The guide of the line under a row: the row's own connector becomes the
/// line that goes on to its next sibling, or nothing; then a line down to the
/// row's first child, when it has one, so the tree stays joined.
fn guide_below(guide: &str, has_child: bool) -> String {
    let down = if has_child { "│ " } else { "  " };
    guide.replace("├─ ", "│  ").replace("└─ ", "   ") + down
}

/// The lines under a row that name every skill its run was given, in full,
/// `✓` before each it opened; wrapped to `width` only when they must be.
/// None for a run with no skills.
fn skills_lines(text: &RowText, guide: &str, has_child: bool, width: usize) -> Vec<Line<'static>> {
    if text.skills.is_empty() {
        return Vec::new();
    }
    // Under the kind, past the live mark and its space, the guide, and the
    // line down to the first child.
    let lead = format!("  {}", guide_below(guide, has_child));
    let indent = text_width(&lead) + text_width(SKILLS_WORD);
    let mut lines = Vec::new();
    let mut spans = vec![
        Span::styled(lead.clone(), theme::faint()),
        Span::styled(SKILLS_WORD, theme::dim()),
    ];
    let mut used = indent;
    let mut first_on_line = true;
    for (name, opened) in &text.skills {
        let shown = match opened {
            true => format!("{OPENED}{name}"),
            false => name.clone(),
        };
        let gap = if first_on_line { "" } else { SKILLS_GAP };
        if !first_on_line && used + gap.len() + text_width(&shown) > width {
            lines.push(Line::from(std::mem::take(&mut spans)));
            spans.push(Span::styled(
                format!("{lead}{}", " ".repeat(text_width(SKILLS_WORD))),
                theme::faint(),
            ));
            used = indent;
        } else if !first_on_line {
            spans.push(Span::raw(gap));
            used += gap.len();
        }
        let style = match opened {
            true => theme::skill_opened(),
            false => theme::dim(),
        };
        used += text_width(&shown);
        spans.push(Span::styled(shown, style));
        first_on_line = false;
    }
    lines.push(Line::from(spans));
    lines
}

/// What a screen with no row says instead.
fn empty_note(data: &WatchData, nav: &Nav) -> &'static str {
    match nav.current() {
        None if data.runs.is_empty() => NO_RUN,
        None => "Nothing to show.",
        Some(_) => "No agent started below this one.",
    }
}

pub fn draw_rows(frame: &mut Frame, area: Rect, data: &WatchData, nav: &Nav) {
    let title = match nav.current() {
        None => "jobs and runs",
        Some(_) => "agents",
    };
    let block = panel(Line::from(vec![
        Span::raw(" "),
        Span::styled(title, theme::accent()),
        Span::raw(" "),
    ]));
    let rows = data.rows(nav.current());
    if rows.is_empty() {
        let paragraph = Paragraph::new(vec![Line::styled(
            empty_note(data, nav),
            theme::dim().add_modifier(Modifier::ITALIC),
        )])
        .centered()
        .wrap(Wrap { trim: true });
        frame.render_widget(paragraph.block(block), area);
        return;
    }
    let selected = nav
        .selected_node()
        .and_then(|node| rows.iter().position(|row| &row.node == node));
    // Two borders, two of padding and the selection mark.
    let columns = columns(area.width.saturating_sub(6));
    let depths: Vec<usize> = rows.iter().map(|row| row.indent).collect();
    let inner = block.inner(area);
    // The lines under a row start where its name cell does, past the mark of
    // the selected row, and run to the panel's edge.
    let mark = 2;
    let below_width = usize::from(inner.width.saturating_sub(mark));
    let mut below: Vec<Vec<Line<'static>>> = Vec::new();
    let table_rows: Vec<Row> = rows
        .iter()
        .zip(tree_guides(&depths))
        .enumerate()
        .filter_map(|(index, (row, guide))| {
            let text = data.row_text(&row.node)?;
            let is_selected = selected == Some(index);
            let cells = columns
                .iter()
                .map(|(column, width)| cell(*column, *width, &text, &guide, is_selected));
            let has_child = depths.get(index + 1).is_some_and(|next| *next > row.indent);
            let lines = skills_lines(&text, &guide, has_child, below_width);
            let height = 1 + u16::try_from(lines.len()).unwrap_or(u16::MAX);
            below.push(lines);
            Some(Row::new(cells.collect::<Vec<_>>()).height(height))
        })
        .collect();
    let widths: Vec<Constraint> = columns
        .iter()
        .map(|(_, width)| Constraint::Length(*width))
        .collect();
    let header: Vec<&str> = columns.iter().map(|(column, _)| column.header()).collect();
    let table = Table::new(table_rows, widths)
        .header(Row::new(header).style(theme::header()))
        .block(block)
        .column_spacing(COLUMN_SPACING)
        .row_highlight_style(theme::selected_row())
        .highlight_symbol(Text::from(Span::styled("▌ ", theme::accent())))
        .highlight_spacing(HighlightSpacing::Always);
    let mut table_state = TableState::default().with_selected(selected);
    frame.render_stateful_widget(table, area, &mut table_state);
    // A table cell cannot span the row, so the skills lines are drawn over the
    // blank lines each row keeps for them, from the first row in view.
    let bottom = inner.y + inner.height;
    let mut y = inner.y + 1;
    for lines in below.iter().skip(table_state.offset()) {
        y += 1;
        for line in lines {
            if y >= bottom {
                return;
            }
            let at = Rect::new(inner.x + mark, y, inner.width.saturating_sub(mark), 1);
            line.clone().render(at, frame.buffer_mut());
            y += 1;
        }
        if y >= bottom {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(inner: u16) -> Vec<Column> {
        columns(inner)
            .into_iter()
            .map(|(column, _)| column)
            .collect()
    }

    #[test]
    fn the_label_gives_way_to_the_pattern_down_to_a_few_columns() {
        let fit = |room| name_and_pattern("Billing export", Some("fan-out+critic"), room);
        let both = |label: &str, value: &str| (label.into(), PATTERN_WORD.into(), value.into());
        assert_eq!(fit(40), both("Billing export", "fan-out+critic"));
        assert_eq!(fit(31), both("Billing…", "fan-out+critic"));
        assert_eq!(fit(22), both("Billing…", "fan-…"));
        assert_eq!(fit(18), ("Billing…".into(), String::new(), String::new()));
        assert_eq!(
            name_and_pattern("Notes", None, 3),
            ("No…".into(), String::new(), String::new())
        );
    }

    #[test]
    fn columns_give_way_from_the_detail_down_and_keep_the_tokens_longest() {
        use Column::*;
        assert_eq!(
            shown(150),
            [Name, State, Model, Time, Tokens, Spend, Hit, Detail]
        );
        assert_eq!(shown(100), [Name, State, Model, Time, Tokens, Spend, Hit]);
        assert_eq!(shown(55), [Name, State, Tokens, Spend]);
        assert_eq!(shown(45), [Name, State, Tokens]);
        assert_eq!(shown(20), [Name, State]);
        for inner in [150, 100, 55] {
            let used: u16 = columns(inner)
                .iter()
                .map(|(_, width)| width + COLUMN_SPACING)
                .sum();
            assert_eq!(
                used - COLUMN_SPACING,
                inner,
                "at {inner} the columns fill the row"
            );
        }
    }
}
