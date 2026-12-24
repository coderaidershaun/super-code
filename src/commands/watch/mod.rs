//! Provides `super-code watch`, a live tree of jobs and agents on a terminal and plain
//! lines elsewhere, to support people and agents so that they see who works and spends.

mod activity;
pub mod data;
mod demo;
mod draw;
mod nav;
mod once;
mod tree;
mod usage;
mod validation;

use draw::{view, workflow};
pub use nav::Node;

use std::io::IsTerminal;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, Event};

use self::data::WatchData;
use self::nav::Nav;
use super::stdout::print_to_stdout;
use super::store_options::StoreOptions;
use crate::error::Error;
use crate::store::{Place, Store};

/// Watch masters, jobs and agents in a live tree or as plain lines.
#[derive(clap::Args)]
#[command(after_help = "\
Use --demo to explore a sample job offline. Press p for the previous stage or n for
the next. The demo never opens a store or calls a vendor.

On a terminal, open a master to see its jobs and pending replies. Select a job to
preview its workflow. Open it to see the agent tree. Job and master totals include
older runs. The tree includes the latest 2,000 runs, live runs and linked history.
Linked continuations share an agent row. Its run number follows the current turn.
“Jobs done” means all assigned jobs finished. Review the request for dependent work.
Agent rows show an assigned skill count. Open an agent to see its skills by name.
A ✓ beside a skill means a tool call referenced one of its files.
Inline skills were supplied in full. Select an agent to read its latest report
along the border. Open it for recent messages and tool activity.

Move with ↑ ↓ or k j. Enter opens the selection, Esc goes back and g goes home.
Press / to filter this list by name, model, state, skill or #run. Press Enter
to keep the matches or Esc to clear. Press a to show only open agents, locked
jobs and their parents.
Space previews agents as you move. Tab expands or restores the summary.
Scroll with [ ] or Page Up and Page Down. When a summary fills the screen,
↑ ↓ also scroll. Press ? for help or q to quit.

The screen refreshes every 2 seconds. A ● marks active work. Counts cover the
open branch. Wrapping up means work was recorded and an agent has yet to exit.
Pausing means an interruption was requested and the agent has yet to exit.
Paused means the job still awaits recovery. Earlier failed attempts keep their
recorded outcome. A retry of the planning decision names its replacement.
A locked job has a busy folder and no live agent. Unavailable means the folder
lock could not be checked. A ≈ marks an estimate until the final
total arrives. Some vendors provide counts only at the end or omit them entirely.
Unknown spend means missing costs prevent a meaningful estimate. A ≥ marks
a positive lower bound. Open the job for the number of runs reporting cost.

In a pipe or with --once, an open halt comes first as a HALT line. Each live run has
one line with purpose, label, run, status, vendor, model, effort, then job and packet
when present. Packet owners also show pattern, musts and negotiables passed, and round.
Master assignments include master and assignment. Runs include step, job_status
and packet_status when known. If the displayed states differ from the stored ones,
job_recorded_status preserves the job outcome and recorded_status=running the process
state. When counts are unavailable, validation gives the reason (changed, missing,
unreadable or invalid). A missing recorder is flagged while its process group is still reserved. Next come elapsed_s, session_id, native_session_ids
when reported, parent (the run whose agent started it), skills (✓ before each opened),
tokens_from (turns for an estimate, end for the vendor total), tokens_input, tokens_output
and cost_usd. The agent number stays fixed across turns. A continuation includes
resumed_from, and after a pause, recovered_from and downtime_ms. `-` means unknown.
Live activity and activity_at describe the latest event, with tool when known.
report and report_at give a recent assistant excerpt. Treat this output as
private. Only the most recent 64 events of each live run are checked.

Clean, Review and Deliver have separate stages. A delivery_pending job needs
preparation. A delivery_failed job includes the error. Check next for the
resume command. Only awaiting_delivery accepts a choice. Local-only results
offer merge and keep. A job line can include workflow and recorded_status.

Masters awaiting a first assignment have their own line. Job lines show idle
assignments, interruptions, pending lead mail and stops. Inspect earlier interruptions
with super-code downtime <JOB>. Stopping means a run or workflow step is still draining. Use super-code inbox --lead <JOB> to
read mail and super-code master resume <MASTER> --release-stop to release a stopped master.

On a terminal, a store that cannot be read shows as a STORE line above the rows, with
what was read last below it, and the view keeps trying; elsewhere it is the halt
store-unreachable.")]
pub struct WatchOptions {
    /// Print live runs and jobs needing attention once, one plain line each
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
    let mut nav = Nav::new(&data);
    let mut last_age = None;
    loop {
        let age = updates.map_or(0, |_| refreshed.elapsed().as_secs());
        if last_age != Some(age) {
            terminal
                .draw(|frame| draw::draw(frame, &data, &mut nav, age))
                .map_err(terminal_error)?;
            last_age = Some(age);
        }
        // The offline demo only changes on input or resize and can block on read.
        if updates.is_none() || event::poll(Duration::from_millis(250)).map_err(terminal_error)? {
            if let Event::Key(key) = event::read().map_err(terminal_error)?
                && nav.handle(key, &mut data)
            {
                return Ok(());
            }
            last_age = None;
        }
        let Some(updates) = updates else { continue };
        while let Ok(update) = updates.try_recv() {
            last_age = None;
            if let Some(at) = apply(&mut data, update) {
                refreshed = at;
                nav.refresh(&data);
            }
        }
    }
}
