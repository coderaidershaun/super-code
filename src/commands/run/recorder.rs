//! Provides the one place a run's events leave from, to support the rule that
//! what is printed is what is stored so that `follow` and `show` replay a run exactly.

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
