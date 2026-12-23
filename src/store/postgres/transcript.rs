//! Provides Postgres transcript writes, to support replay after interruptions
//! so that each recorded outcome and its result event agree.

use super::{Param, Postgres};
use crate::error::Error;
use crate::store::records::stored_count;
use crate::vendors::event::{Outcome, Status, Stream};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

// A recorder is the only writer of its run. Keep one position per stream,
// not a growing list of old runs. Reconnects must reuse the position of
// the interrupted write, even when consecutive lines are identical.
#[derive(Default)]
pub(super) struct Transcript {
    events: Mutex<Option<(i64, i64)>>,
    lines: Mutex<Option<(i64, i64)>>,
}

impl Postgres {
    fn append(
        &self,
        run: i64,
        table: &str,
        position: &Mutex<Option<(i64, i64)>>,
        write: impl FnOnce(i64) -> Result<u64, Error>,
    ) -> Result<(), Error> {
        let mut last = position.lock().unwrap_or_else(PoisonError::into_inner);
        let seq = match *last {
            Some((prior, seq)) if prior == run => seq + 1,
            _ => {
                let sql = format!(
                    "SELECT COALESCE(MAX(seq), 0) + 1 FROM {table} WHERE project = $1 AND run_id = $2"
                );
                self.call(|db| db.query_one(&sql, &[self.project(), &run])?.try_get(0))?
            }
        };
        if write(seq)? != 1 {
            return Err(Error::Database {
                endpoint: self.endpoint().to_owned(),
                cause: format!("run {run} already has a different {table} at position {seq}"),
            });
        }
        *last = Some((run, seq));
        Ok(())
    }

    /// Appends one normalised event, already encoded as a JSON line.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn add_event(&self, run: i64, body: &str) -> Result<(), Error> {
        let sql = "INSERT INTO event (project, run_id, seq, body) VALUES ($1, $2, $3, $4::text::json) \
                   ON CONFLICT (project, run_id, seq) DO UPDATE SET seq = EXCLUDED.seq \
                   WHERE event.body::text = EXCLUDED.body::text";
        self.append(run, "event", &self.transcript.events, |seq| {
            self.execute(sql, &[self.project(), &run, &seq, &body])
        })
    }

    /// Appends one line exactly as the vendor wrote it.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn add_raw_line(
        &self,
        run: i64,
        stream: Stream,
        line: &str,
    ) -> Result<(), Error> {
        let sql = "INSERT INTO raw_line (project, run_id, seq, stream, line) VALUES ($1, $2, $3, $4, $5) \
                   ON CONFLICT (project, run_id, seq) DO UPDATE SET seq = EXCLUDED.seq \
                   WHERE raw_line.stream = EXCLUDED.stream AND raw_line.line = EXCLUDED.line";
        self.append(run, "raw_line", &self.transcript.lines, |seq| {
            self.execute(sql, &[self.project(), &run, &seq, &stream.as_str(), &line])
        })
    }

    /// Saves the session id and model as soon as the vendor tells them, so a
    /// run that is killed later can still be resumed.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn note_session(&self, run: i64, outcome: &Outcome) -> Result<(), Error> {
        let sql = "UPDATE run SET session_id = COALESCE($3, session_id), model_reported = $4, native_session_ids = $5 \
                   WHERE project = $1 AND id = $2";
        let values: [Param<'_>; 5] = [
            self.project(),
            &run,
            &outcome.session_id,
            &outcome.model,
            &serde_json::json!(outcome.native_session_ids),
        ];
        self.execute(sql, &values).map(|_| ())
    }

    /// Closes a run's row with how it ended.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn finish_run(
        &self,
        run: i64,
        status: Status,
        exit_code: Option<i32>,
        duration: Duration,
        outcome: &Outcome,
        result: &str,
    ) -> Result<(), Error> {
        let usage = &outcome.usage;
        let duration_ms = i64::try_from(duration.as_millis()).unwrap_or(i64::MAX);
        // The vendor's own total, when it gave one, replaces the counts summed
        // while the run went; when it gave none, those counts stay as they are.
        let has_total = usage.has_any();
        let counted = |column: &str, slot: usize| {
            format!("{column} = CASE WHEN $15 THEN ${slot} ELSE {column} END")
        };
        let sql = format!(
            "WITH finished AS (UPDATE run SET ended_at = now(), status = $3, exit_code = $4, duration_ms = $5, \
             session_id = COALESCE($6, session_id), model_reported = $7, final_message = $8, cost_usd = $9, \
             {}, {}, {}, {}, {}, interruption = $16, native_session_ids = $17, tokens_from = CASE WHEN $15 THEN 'end' ELSE tokens_from END \
             WHERE project = $1 AND id = $2 AND status = 'running' RETURNING id) \
             INSERT INTO event (project, run_id, seq, body) \
             SELECT $1, id, (SELECT COALESCE(MAX(seq), 0) + 1 FROM event WHERE project = $1 AND run_id = $2), \
                    $18::text::json FROM finished",
            counted("tokens_input", 10),
            counted("tokens_output", 11),
            counted("tokens_cache_read", 12),
            counted("tokens_cache_write", 13),
            counted("tokens_reasoning", 14),
        );
        let values: [Param<'_>; 18] = [
            self.project(),
            &run,
            &status.as_str(),
            &exit_code,
            &duration_ms,
            &outcome.session_id,
            &outcome.model,
            &outcome.final_message,
            &outcome.cost_usd,
            &stored_count(usage.input_tokens),
            &stored_count(usage.output_tokens),
            &stored_count(usage.cache_read_tokens),
            &stored_count(usage.cache_write_tokens),
            &stored_count(usage.reasoning_tokens),
            &has_total,
            &outcome.interruption.map(|reason| reason.as_str()),
            &serde_json::json!(outcome.native_session_ids),
            &result,
        ];
        self.execute(&sql, &values).map(|_| ())
    }
}
