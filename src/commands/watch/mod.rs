//! Provides `super-code watch`, a live tree of jobs and agents on a terminal and plain
//! lines elsewhere, to support people and agents so that they see who works and spends.

pub mod data;
mod demo;
mod draw;
mod facts;
mod nav;
mod once;
mod readable;
mod rows;
mod summary;
mod theme;
mod view;
mod workflow;

pub use nav::Node;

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
use crate::store::{Place, Store};

/// Watch every job and agent: a live tree on a terminal, one line per run in progress elsewhere.
#[derive(clap::Args)]
#[command(after_help = "\
Use --demo to explore a sample job offline. Press p for the previous stage or n for
the next. The demo never opens a store or calls a vendor.

On a terminal, select a job to preview its workflow. Open it to see the agent tree.
Each row shows an assigned skill count. Open an agent to see its skills by name.
A ✓ beside a skill means a tool call referenced one of its files.

Use ↑ ↓ (or k j) to select a row, Enter to open it, Esc to go back and g to go home.
Use [ and ] to scroll the summary by line or Page Up and Page Down to move by page.
With no child agents, ↑ ↓ also scroll the summary. Press ? for all keys or q to quit.

The screen refreshes every 2 seconds. A ● marks a row with work in progress,
including child agents. A ≈ marks a live token estimate until the vendor's final
total arrives. Some vendors provide counts only at the end or omit them entirely.

Elsewhere, or with --once: one line for each run in progress: purpose, label, run, status,
vendor, model, effort, then job and packet when it has them, the orchestrator of a packet
also pattern, musts and negotiables passed, and round; then elapsed_s, parent (the run
whose agent started it), skills (✓ before each opened), tokens_from (turns while the counts are a tally, end
once they are the vendor's total), tokens_input, tokens_output, cost_usd. `-` stands for
not yet known. An open halt comes first as a HALT line; a stopped request keeps a line
with what was blocked and why.

On a terminal, a store that cannot be read shows as a STORE line above the rows, with
what was read last below it, and the view keeps trying; elsewhere it is the halt
store-unreachable.")]
pub struct WatchOptions {
    /// Print the runs in progress once, one plain line each, and end
    #[arg(long)]
    once: bool,

    /// Explore the workflow with an offline example. Press p or n to change stage
    #[arg(long)]
    demo: bool,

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
    let plain = options.once || !std::io::stdout().is_terminal();
    if options.demo {
        if plain {
            return print_to_stdout(&demo::plain());
        }
        return interactive(None, demo::sample(demo::BUILD), Instant::now());
    }
    if plain {
        return print_to_stdout(&once::lines(&options.store.open(cwd)?)?);
    }
    let place = options.store.place(cwd)?;
    let shown = place.shown()?;
    let (sender, updates) = mpsc::channel();
    thread::spawn(move || load_until_quit(place, &sender));
    // Most stores answer at once; one that does not is said on the screen.
    let first = updates
        .recv_timeout(Duration::from_secs(1))
        .unwrap_or_else(|_| Err(format!("connecting to {shown} ... no answer yet")));
    let mut data = WatchData::new(Vec::new(), Vec::new(), Vec::new(), shown);
    let read = apply(&mut data, first);
    interactive(Some(&updates), data, read.unwrap_or_else(Instant::now))
}

fn interactive(
    updates: Option<&Receiver<Result<WatchData, String>>>,
    data: WatchData,
    read: Instant,
) -> Result<(), Error> {
    // The guard comes first: a start that fails half way can leave raw mode on.
    let _restore = TerminalGuard;
    let terminal = ratatui::try_init().map_err(|source| Error::Terminal { source })?;
    event_loop(terminal, updates, data, read)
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
    updates: Option<&Receiver<Result<WatchData, String>>>,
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
            .draw(|frame| nav.scroll = draw::draw(frame, &data, &nav, age))
            .map_err(terminal_error)?;
        if event::poll(Duration::from_millis(250)).map_err(terminal_error)?
            && let Event::Key(key) = event::read().map_err(terminal_error)?
        {
            let key = Key::of(&key);
            if !nav.is_help_shown
                && let Some(done) = data.demo.and_then(|done| demo::next(done, key))
            {
                data = demo::sample(done);
                // An agent has no workflow. Show the job again when stepping.
                nav.at.truncate(1);
                nav.scroll = Default::default();
                nav = nav.refreshed(&data);
                continue;
            }
            let (next, action) = on_key(&nav, key, &data);
            if action == Action::Quit {
                return Ok(());
            }
            nav = next;
        }
        let Some(updates) = updates else { continue };
        while let Ok(update) = updates.try_recv() {
            if let Some(at) = apply(&mut data, update) {
                refreshed = at;
                nav = nav.refreshed(&data);
            }
        }
    }
}
