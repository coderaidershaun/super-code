//! Provides `super-code watch`, a live tree of jobs and agents on a terminal and plain
//! lines elsewhere, to support people and agents so that they see who works and spends.

mod data;
mod draw;
mod facts;
mod nav;
mod once;
mod rows;
mod theme;
mod view;

use std::io::IsTerminal;
use std::path::Path;
use std::time::{Duration, Instant};

use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, Event};

use self::data::WatchData;
use self::nav::{Action, Key, Nav, on_key};
use super::stdout::print_to_stdout;
use super::store_options::StoreOptions;
use crate::error::Error;
use crate::store::Store;

/// Watch every job and agent: a live tree on a terminal, one line per run in progress elsewhere.
#[derive(clap::Args)]
#[command(after_help = "\
On a terminal: every job and every run of the store, newest first, each run under the run
whose agent started it, else under its job. A row shows the run's kind (orchestrator,
worker, helper, decision, lens, audit, agent), its label else its purpose, state, model,
time, tokens, spend and cache hit, and a run given skills has a line under its row that
names each, ✓ before each it opened; the panel above the rows gives the facts of
the job or run in view, the skills it was given and the skill files it opened. Tokens
with ≈ are a tally of each model call while the run goes (Claude, agy); the vendor's
total replaces it at the end. Codex and Cursor report tokens only at the end, Copilot
not at all. The data is read again every 2 seconds. Up and Down (or k and j) move,
Enter (or Right, l) goes into a row, Esc (or Left, h, Backspace) goes up, Home or g
goes home, ? shows the keys, q quits.

Elsewhere, or with --once: one line for each run in progress: purpose, label, run, status,
vendor, model, effort, then job and packet when it has them, the orchestrator of a packet
also pattern, musts and negotiables passed, and round; then elapsed_s, parent (the run
whose agent started it), skills (✓ before each opened), tokens_from (turns while the counts are a tally, end
once they are the vendor's total), tokens_input, tokens_output, cost_usd. `-` stands for
not yet known. An open halt comes first as a HALT line; a stopped request keeps a line
with what was blocked and why.")]
pub struct WatchOptions {
    /// Print the runs in progress once, one plain line each, and end
    #[arg(long)]
    once: bool,

    #[command(flatten)]
    store: StoreOptions,
}

/// How long the data stays as read before the next refresh.
const REFRESH: Duration = Duration::from_secs(2);

/// Puts the terminal back when it goes out of scope, on every way out of
/// the loop: a quit, an error, or a panic that unwinds.
struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        ratatui::restore();
    }
}

/// # Errors
/// The errors of the store, [`Error::Stdout`], and [`Error::Terminal`] when
/// the terminal cannot be drawn on or read.
pub fn run(cwd: &Path, options: &WatchOptions) -> Result<(), Error> {
    let store = options.store.open(cwd)?;
    if options.once || !std::io::stdout().is_terminal() {
        return print_to_stdout(&once::lines(&store)?);
    }
    let first = WatchData::load(&store)?;
    // The guard comes first: a start that fails half way can leave raw mode on.
    let _restore = TerminalGuard;
    let terminal = ratatui::try_init().map_err(|source| Error::Terminal { source })?;
    event_loop(terminal, &store, first)
}

fn event_loop(mut terminal: DefaultTerminal, store: &Store, first: WatchData) -> Result<(), Error> {
    let terminal_error = |source| Error::Terminal { source };
    let mut data = first;
    let mut refreshed = Instant::now();
    let mut nav = Nav::default().refreshed(&data);
    loop {
        let age = refreshed.elapsed().as_secs();
        terminal
            .draw(|frame| draw::draw(frame, &data, &nav, age))
            .map_err(terminal_error)?;
        let wait = REFRESH
            .saturating_sub(refreshed.elapsed())
            .min(Duration::from_secs(1));
        if event::poll(wait).map_err(terminal_error)?
            && let Event::Key(key) = event::read().map_err(terminal_error)?
        {
            let (next, action) = on_key(&nav, Key::of(&key), &data);
            if action == Action::Quit {
                return Ok(());
            }
            nav = next;
        }
        if refreshed.elapsed() >= REFRESH {
            data = WatchData::load(store)?;
            nav = nav.refreshed(&data);
            refreshed = Instant::now();
        }
    }
}
