//! Provides the colours and glyphs of `super-code watch`, to support a screen read at
//! a glance so that every screen colours the same value the same way.

use ratatui::style::{Color, Modifier, Style};

use super::nav::Kind;

// Colours from the 256-colour palette, which nearly every terminal shows the
// same way. Full RGB colour is not used: some terminals, such as older macOS
// Terminal, turn it into the nearest wrong colour.
const BLUE: Color = Color::Indexed(75);
const SKY: Color = Color::Indexed(111);
const LAVENDER: Color = Color::Indexed(147);
const PURPLE: Color = Color::Indexed(141);
const ORCHID: Color = Color::Indexed(176);
const TEAL: Color = Color::Indexed(80);
const GREEN: Color = Color::Indexed(114);
const MINT: Color = Color::Indexed(78);
const AMBER: Color = Color::Indexed(214);
const PEACH: Color = Color::Indexed(215);
const ORANGE: Color = Color::Indexed(209);
const RED: Color = Color::Indexed(203);
const SLATE: Color = Color::Indexed(110);
const GREY: Color = Color::Indexed(245);
const DARK_GREY: Color = Color::Indexed(240);
const MUTED_BORDER: Color = Color::Indexed(60);
const SELECTED_BACKGROUND: Color = Color::Indexed(237);
const BRIGHT: Color = Color::Indexed(255);
const INK: Color = Color::Indexed(16);

fn fg(color: Color) -> Style {
    Style::new().fg(color)
}

pub(super) fn accent() -> Style {
    fg(SKY).add_modifier(Modifier::BOLD)
}

pub(super) fn border() -> Style {
    fg(MUTED_BORDER)
}

pub(super) fn dim() -> Style {
    fg(GREY)
}

pub(super) fn faint() -> Style {
    fg(DARK_GREY)
}

/// A tool call named a file of this assigned skill.
pub(super) fn skill_opened() -> Style {
    fg(GREEN).add_modifier(Modifier::BOLD)
}

pub(super) fn header() -> Style {
    fg(LAVENDER).add_modifier(Modifier::BOLD)
}

pub(super) fn id() -> Style {
    fg(SKY)
}

/// The badge at the left of the top bar.
pub(super) fn badge() -> Style {
    Style::new().fg(INK).bg(SKY).add_modifier(Modifier::BOLD)
}

/// A key name in the footer.
pub(super) fn key() -> Style {
    fg(SKY).add_modifier(Modifier::BOLD)
}

/// An open halt: no work goes on until a person clears it.
pub(super) fn halt() -> Style {
    fg(RED).add_modifier(Modifier::BOLD)
}

/// The selected row gets a background only, so the colours of its cells stay.
pub(super) fn selected_row() -> Style {
    Style::new()
        .bg(SELECTED_BACKGROUND)
        .add_modifier(Modifier::BOLD)
}

/// Plain text on the selected row. Without it, a light terminal theme would
/// draw dark text on the dark selection background.
pub(super) fn selected_text() -> Style {
    fg(BRIGHT)
}

/// The glyph and style of a job's status, from its folder to its clean-up.
pub(super) fn job_status(status: &str) -> (&'static str, Style) {
    match status {
        "running" | "cleaning" | "reviewing" | "delivering" => {
            ("▶", fg(AMBER).add_modifier(Modifier::BOLD))
        }
        "ready" | "wrapping_up" | "to clean" | "to review" | "to deliver" => ("◇", fg(AMBER)),
        "busy" => ("◇", fg(ORANGE)),
        "created" | "planning" => ("○", fg(SLATE)),
        "session" | "interactive session" => ("◎", fg(LAVENDER)),
        "confirmed" => ("◇", fg(PURPLE)),
        "combined" | "applied" => ("◆", fg(ORCHID)),
        "verified" | "built" | "jobs done" => ("✓", fg(GREEN)),
        "finished" => ("★", fg(MINT).add_modifier(Modifier::BOLD)),
        "stopped" | "blocked" | "pausing" | "unavailable" | "paused" | "stopping" | "orphaned"
        | "failed" | "prep failed" | "unapplied" | "halted" | "partial" | "missing" => {
            ("■", fg(ORANGE).add_modifier(Modifier::BOLD))
        }
        "assigned" | "review" | "revise" | "attention" => ("◇", fg(AMBER)),
        "removed" => ("–", dim()),
        _ => ("·", dim()),
    }
}

/// The glyph and style of a run's status.
pub(super) fn run_status(status: &str) -> (&'static str, Style) {
    match status {
        "running" => ("▶", fg(AMBER).add_modifier(Modifier::BOLD)),
        "completed" => ("✓", fg(GREEN)),
        "wrapping_up" => job_status(status),
        "failed" => ("✗", fg(RED).add_modifier(Modifier::BOLD)),
        "killed" | "orphaned" => ("✗", fg(RED)),
        "stopping" | "stopped" | "pausing" | "paused" | "halted" => ("■", fg(ORANGE)),
        "retried" => ("↻", dim()),
        _ => ("?", dim()),
    }
}

/// One colour for each model family, whatever the version or vendor.
pub(super) fn model(model: &str) -> Style {
    if model.contains("opus") {
        fg(ORCHID)
    } else if model.contains("sonnet") {
        fg(BLUE)
    } else if model.contains("haiku") {
        fg(GREEN)
    } else if model.contains("fable") {
        fg(PEACH)
    } else if model.contains("gpt") {
        fg(TEAL)
    } else if model.contains("gemini") {
        fg(AMBER)
    } else {
        fg(SLATE)
    }
}

pub(super) fn activity_mark(state: &str) -> (&'static str, Style) {
    if state == "running" {
        live(true)
    } else {
        run_status(state)
    }
}

pub(super) fn live(is_live: bool) -> (&'static str, Style) {
    if is_live {
        ("●", fg(AMBER))
    } else {
        (" ", dim())
    }
}

/// An orchestrator's pattern after its name.
pub(super) fn pattern() -> Style {
    fg(LAVENDER)
}

/// One colour for each kind, from the job down to a helper.
pub(super) fn kind(kind: Kind) -> Style {
    match kind {
        Kind::Master => fg(SKY).add_modifier(Modifier::BOLD),
        Kind::Lead => fg(LAVENDER),
        Kind::Job => fg(PURPLE).add_modifier(Modifier::BOLD),
        Kind::Orchestrator | Kind::CodeLead => fg(BLUE),
        Kind::Worker => fg(TEAL),
        Kind::Helper | Kind::Agent => fg(SLATE),
        Kind::Decision => fg(ORCHID),
        Kind::CleanUp => fg(PEACH),
    }
}
