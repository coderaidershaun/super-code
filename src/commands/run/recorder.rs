//! Provides one event recorder, to support concise handoffs between agents
//! so that `watch` and `show` still see every event regardless of stdout.

use super::super::stdout::print_line_to_stdout;
use crate::error::Error;
use crate::store::{OpenHalt, RunEnd, RunStop, Store};
use crate::vendors::Interruption;
use crate::vendors::event::{Event, Outcome, Status, Stream};

pub(super) enum Stopped {
    Interrupted,
    TimedOut(u64),
    Halted(OpenHalt),
    Requested(RunStop),
    Paused(Interruption),
}

impl Stopped {
    pub(super) fn interruption(&self) -> Option<Interruption> {
        match self {
            Self::Interrupted => Some(Interruption::Interrupted),
            Self::TimedOut(_) => Some(Interruption::Timeout),
            Self::Requested(RunStop::Master) => Some(Interruption::Stopped),
            Self::Paused(reason) => Some(*reason),
            Self::Halted(halt) if halt.code == "store-lost" => Some(Interruption::StoreLost),
            Self::Halted(_) => Some(Interruption::Halted),
            Self::Requested(_) => None,
        }
    }

    pub(super) fn message(&self) -> String {
        match self {
            Self::Interrupted => "super-code was interrupted and stopped the vendor".to_owned(),
            Self::Halted(halt) => format!("stopped by the halt {}: {}", halt.code, halt.message),
            Self::Requested(reason) => format!("stopped by super-code: {}", reason.reason()),
            Self::TimedOut(seconds) => {
                format!("the run passed its timeout of {seconds} s and was stopped")
            }
            Self::Paused(reason) => format!("the agent requested a pause ({})", reason.as_str()),
        }
    }
}

/// Always store every event. Internal decisions have their own JSON output.
pub(in crate::commands) enum Output {
    All,
    Summary,
    Silent,
}

pub(super) struct Recorder<'a> {
    pub(super) store: &'a Store,
    pub(super) run: i64,
    pub(super) output: Output,
    pub(super) started: std::time::Instant,
    pub(super) recovering_worker: bool,
}

/// The cost of the runs `run` resumes, back to the session's first: what a
/// vendor that reports the whole session's cost has counted already.
///
/// # Errors
/// The errors of the store.
pub(super) fn session_cost(
    store: &Store,
    resumed_from: Option<i64>,
    session: &str,
) -> Result<f64, Error> {
    let mut cost = 0.0;
    let mut current = resumed_from;
    while let Some(id) = current {
        let run = store.run(Some(id))?;
        if run.session_id.as_deref() != Some(session) {
            break;
        }
        cost += run.cost_usd.unwrap_or(0.0);
        current = run.resumed_from.filter(|previous| *previous < id);
    }
    Ok(cost)
}

impl Recorder<'_> {
    pub(super) fn close(
        &self,
        status: Status,
        exit_code: Option<i32>,
        mut outcome: Outcome,
    ) -> Result<Status, Error> {
        // A failed resume cannot certify the edits the interrupted worker
        // left behind. Keep the new turn eligible for the next continuation.
        if self.recovering_worker && status == Status::Failed {
            outcome
                .interruption
                .get_or_insert(Interruption::ResumeFailed);
        }
        let (status, body) = self.store.finish_and_encode(RunEnd {
            run: self.run,
            status,
            exit_code,
            duration: self.started.elapsed(),
            outcome: &outcome,
        })?;
        if !matches!(self.output, Output::Silent) {
            print_line_to_stdout(&body)?;
        }
        Ok(status)
    }

    pub(super) fn pause(&self) -> Result<Option<Stopped>, Error> {
        Ok(self.store.requested_pause(self.run)?.map(Stopped::Paused))
    }

    /// Store first, then forward the selected events as individual JSON lines.
    ///
    /// # Errors
    /// [`Error::Store`] and [`Error::Stdout`].
    pub(super) fn emit(&self, event: &Event) -> Result<(), Error> {
        let body = encode(event);
        self.store.add_event(self.run, &body)?;
        match self.output {
            Output::Silent => Ok(()),
            Output::Summary
                if matches!(
                    event,
                    Event::Text { .. } | Event::ToolCall { .. } | Event::ToolResult { .. }
                ) =>
            {
                Ok(())
            }
            _ => print_line_to_stdout(&body),
        }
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
