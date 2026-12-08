//! Provides `super-code watch`, one line for each run in progress, to support a
//! person or an orchestrator so that they see at a glance which agents are at work.

use std::collections::BTreeSet;
use std::io::IsTerminal;
use std::path::Path;
use std::thread;
use std::time::Duration;

use super::fields::optional_field;
use super::halt::halt_line;
use super::runs::identity_fields;
use super::stdout::print_to_stdout;
use super::store_options::StoreOptions;
use crate::error::Error;
use crate::store::{RunRecord, Store};

/// Watch the runs in progress: one line each, what the agent is for first.
#[derive(clap::Args)]
#[command(
    after_help = "Each line: purpose, label, run, status, vendor, model, effort, \
                        elapsed_s, tokens_input, tokens_output, cost_usd. Most vendors report \
                        tokens and cost only when the run ends; `-` stands for not yet known.\n\
                        On a terminal the view redraws every second, keeps a run that ended \
                        while it was watched, and stays until interrupted. Elsewhere, or with \
                        --once, it prints the runs in progress once and ends."
)]
pub struct WatchOptions {
    /// Print the runs in progress once and end
    #[arg(long)]
    once: bool,

    #[command(flatten)]
    store: StoreOptions,
}

const REDRAW_INTERVAL: Duration = Duration::from_secs(1);
/// Moves the cursor home and clears the terminal.
const CLEAR_SCREEN: &str = "\x1b[H\x1b[2J";
/// More runs than this are never in progress at once in one project.
const NEWEST_RUNS: u32 = 500;

/// # Errors
/// The errors of the store, and [`Error::Stdout`].
pub fn run(cwd: &Path, options: &WatchOptions) -> Result<(), Error> {
    let store = options.store.open(cwd)?;
    let mut watched = BTreeSet::new();
    if options.once || !std::io::stdout().is_terminal() {
        return print_to_stdout(&view(&store, &mut watched)?);
    }
    loop {
        let lines = view(&store, &mut watched)?;
        print_to_stdout(&format!("{CLEAR_SCREEN}{lines}"))?;
        thread::sleep(REDRAW_INTERVAL);
    }
}

/// The lines of the runs in progress, and of the runs in `watched` that have
/// ended since; every run shown joins `watched`.
fn view(store: &Store, watched: &mut BTreeSet<i64>) -> Result<String, Error> {
    store.close_abandoned_runs()?;
    let mut runs = store.runs(None, None, NEWEST_RUNS)?;
    runs.retain(|run| run.status == "running" || watched.contains(&run.run));
    runs.reverse();
    watched.extend(runs.iter().map(|run| run.run));
    // An open halt is the first thing a person must see: no work goes on.
    let halts = store.halts(false)?;
    let halts = halts
        .iter()
        .map(|halt| format!("HALT {}\n", halt_line(halt)));
    Ok(halts
        .chain(runs.iter().map(|run| watch_line(run) + "\n"))
        .collect())
}

fn watch_line(run: &RunRecord) -> String {
    let elapsed_s = run.elapsed_ms / 1000;
    [
        identity_fields(run),
        format!("elapsed_s={elapsed_s}"),
        optional_field("tokens_input", run.tokens_input.as_ref()),
        optional_field("tokens_output", run.tokens_output.as_ref()),
        optional_field("cost_usd", run.cost_usd.as_ref()),
    ]
    .join(" ")
}
