//! Provides the one place a run's events leave from, to support the rule that
//! what is printed is what is stored so that `watch` and `show` replay a run exactly.

use super::super::stdout::print_line_to_stdout;
use crate::error::Error;
use crate::store::Store;
use crate::vendors::event::{Event, Stream};

pub(super) struct Recorder<'a> {
    pub(super) store: &'a Store,
    pub(super) run: i64,
    /// Print each event. A command whose stdout is its own answer records
    /// the events without printing them.
    pub(super) prints_events: bool,
    /// What the session cost before this run, for a vendor that reports a
    /// resumed session's whole cost: taken off, so each run holds its own.
    pub(super) cost_before: f64,
}

/// The cost of the runs `run` resumes, back to the session's first: what a
/// vendor that reports the whole session's cost has counted already.
///
/// # Errors
/// The errors of the store.
pub(super) fn session_cost(store: &Store, resumed_from: Option<i64>) -> Result<f64, Error> {
    let mut cost = 0.0;
    let mut current = resumed_from;
    while let Some(id) = current {
        let run = store.run(Some(id))?;
        cost += run.cost_usd.unwrap_or(0.0);
        current = run.resumed_from;
    }
    Ok(cost)
}

impl Recorder<'_> {
    /// Stores the event, then prints it as one JSON line.
    ///
    /// # Errors
    /// [`Error::Store`] and [`Error::Stdout`].
    pub(super) fn emit(&self, event: &Event) -> Result<(), Error> {
        let body = encode(event);
        self.store.add_event(self.run, &body)?;
        if !self.prints_events {
            return Ok(());
        }
        print_line_to_stdout(&body)
    }

    /// Stores a line of the vendor untouched, in its own table: never among
    /// the stored events.
    ///
    /// # Errors
    /// [`Error::Store`].
    pub(super) fn keep_raw(&self, stream: Stream, line: &str) -> Result<(), Error> {
        self.store.add_raw_line(self.run, stream, line)
    }
}

fn encode(event: &Event) -> String {
    serde_json::to_string(event).expect("an event of strings, numbers and JSON always encodes")
}
