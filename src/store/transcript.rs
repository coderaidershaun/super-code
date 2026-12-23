//! Provides one terminal record, to support interrupted writes so that
//! a finished run always has the corresponding result in its transcript.

use super::{Backend, Store};
use crate::error::Error;
use crate::vendors::event::{Event, Outcome, Status};
use std::time::Duration;

impl Store {
    /// Closes a run and appends its final event in the same transaction.
    ///
    /// # Errors
    /// Returns the storage error if either write fails.
    pub fn finish_run(
        &self,
        run: i64,
        status: Status,
        exit_code: Option<i32>,
        duration: Duration,
        outcome: &Outcome,
    ) -> Result<(), Error> {
        self.finish_and_encode(run, status, exit_code, duration, outcome)
            .map(|_| ())
    }

    /// Print the very same bytes stored for a later `show --events`.
    pub(crate) fn finish_and_encode(
        &self,
        run: i64,
        status: Status,
        exit_code: Option<i32>,
        duration: Duration,
        outcome: &Outcome,
    ) -> Result<String, Error> {
        let result = serde_json::json!(Event::Result {
            run,
            status,
            interruption: outcome.interruption,
            exit_code,
            session_id: outcome.session_id.clone(),
            model: outcome.model.clone(),
            final_message: outcome.final_message.clone(),
            usage: outcome.usage.clone(),
            cost_usd: outcome.cost_usd,
            duration_ms: u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
        })
        .to_string();
        match &self.backend {
            Backend::Sqlite(db) => {
                db.finish_run(run, status, exit_code, duration, outcome, &result)?
            }
            Backend::Postgres(db) => {
                db.finish_run(run, status, exit_code, duration, outcome, &result)?
            }
        }
        Ok(result)
    }
}
