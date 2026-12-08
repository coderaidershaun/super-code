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
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, Event};

use self::data::WatchData;
use self::nav::{Action, Key, Nav, on_key};
use super::stdout::print_to_stdout;
use super::store_options::StoreOptions;
use crate::error::Error;
use crate::store::{Endpoint, Place, Store};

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
with what was blocked and why.

On a terminal, a database that cannot be read shows as a STORE line above the rows, with
what was read last below it, and the view keeps trying; elsewhere it is the halt
store-unreachable.")]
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
    if options.once || !std::io::stdout().is_terminal() {
        return print_to_stdout(&once::lines(&options.store.open(cwd)?)?);
    }
    let place = options.store.place(cwd)?;
    let endpoint = Endpoint::parse(&place.url).map_err(|reason| Error::DatabaseUrl { reason })?;
    let (sender, updates) = mpsc::channel();
    thread::spawn(move || load_until_quit(place, &sender));
    // Most stores answer at once; one that does not is said on the screen.
    let first = updates
        .recv_timeout(Duration::from_secs(1))
        .unwrap_or_else(|_| {
            Err(format!(
                "connecting to {} ... no answer yet",
                endpoint.shown()
            ))
        });
    let mut data = WatchData::new(
        Vec::new(),
        Vec::new(),
        Vec::new(),
        endpoint.shown().to_owned(),
    );
    let read = apply(&mut data, first);
    // The guard comes first: a start that fails half way can leave raw mode on.
    let _restore = TerminalGuard;
    let terminal = ratatui::try_init().map_err(|source| Error::Terminal { source })?;
    event_loop(terminal, &updates, data, read.unwrap_or_else(Instant::now))
}

/// Reads the store on its own thread, so that a database that is slow or gone
/// never freezes the screen: each reading, or why it failed, goes to the view
/// until the view has quit.
fn load_until_quit(place: Place, sender: &Sender<Result<WatchData, String>>) {
    let mut store: Option<Store> = None;
    loop {
        let opened = match store.take() {
            Some(open) => Ok(open),
            None => Store::open(place.clone()),
        };
        let loaded = opened.and_then(|open| {
            let data = WatchData::load(&open);
            // A store that was lost is opened again next time.
            if !matches!(data, Err(Error::StoreUnreachable { .. })) {
                store = Some(open);
            }
            data
        });
        if sender
            .send(loaded.map_err(|error| error.to_string()))
            .is_err()
        {
            return;
        }
        thread::sleep(REFRESH);
    }
}

/// Takes in one reading: new data, or why there is none, over the old data.
/// Returns when new data was read.
fn apply(data: &mut WatchData, update: Result<WatchData, String>) -> Option<Instant> {
    match update {
        Ok(fresh) => {
            *data = fresh;
            Some(Instant::now())
        }
        Err(problem) => {
            data.unreadable = Some(problem);
            None
        }
    }
}

fn event_loop(
    mut terminal: DefaultTerminal,
    updates: &Receiver<Result<WatchData, String>>,
    first: WatchData,
    read: Instant,
) -> Result<(), Error> {
    let terminal_error = |source| Error::Terminal { source };
    let mut data = first;
    let mut refreshed = read;
    let mut nav = Nav::default().refreshed(&data);
    loop {
        let age = refreshed.elapsed().as_secs();
        terminal
            .draw(|frame| draw::draw(frame, &data, &nav, age))
            .map_err(terminal_error)?;
        if event::poll(Duration::from_millis(250)).map_err(terminal_error)?
            && let Event::Key(key) = event::read().map_err(terminal_error)?
        {
            let (next, action) = on_key(&nav, Key::of(&key), &data);
            if action == Action::Quit {
                return Ok(());
            }
            nav = next;
        }
        while let Ok(update) = updates.try_recv() {
            if let Some(at) = apply(&mut data, update) {
                refreshed = at;
                nav = nav.refreshed(&data);
            }
        }
    }
}
