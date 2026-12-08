//! Provides `super-code follow`, a run's events as they are recorded, to support
//! watching so that a second agent or a person sees a live run without owning it.

use std::path::Path;
use std::thread;
use std::time::Duration;

use super::stdout::print_to_stdout;
use super::store_options::StoreOptions;
use crate::error::Error;

/// Follow a run: print its events so far, then each new one until the run ends.
#[derive(clap::Args)]
#[command(
    after_help = "Prints the same JSON lines as `super-code run`. Ends at once for a \
                        run that is already over."
)]
pub struct FollowOptions {
    /// The run's number, as `super-code runs` lists it [default: the newest run]
    run: Option<i64>,

    #[command(flatten)]
    store: StoreOptions,
}

const POLL_INTERVAL: Duration = Duration::from_millis(200);

/// # Errors
/// [`Error::RunNotFound`] or [`Error::NoRuns`], the errors of the store, and
/// [`Error::Stdout`].
pub fn run(cwd: &Path, options: &FollowOptions) -> Result<(), Error> {
    let store = options.store.open(cwd)?;
    let run = store.run(options.run)?.run;
    let mut last_seen = 0;
    loop {
        // The status is read before the events, so the events of a run that
        // ends between the two reads are still printed in this round.
        store.close_abandoned_runs()?;
        let is_over = store.run(Some(run))?.status != "running";
        let events = store.events_after(run, last_seen)?;
        if let Some((newest, _)) = events.last() {
            last_seen = *newest;
        }
        let lines: String = events.iter().map(|(_, body)| format!("{body}\n")).collect();
        print_to_stdout(&lines)?;
        if is_over {
            return Ok(());
        }
        thread::sleep(POLL_INTERVAL);
    }
}
