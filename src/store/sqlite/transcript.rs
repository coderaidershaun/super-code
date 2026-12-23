//! Provides Sqlite transcript writes, to support replay after interruptions
//! so that each recorded outcome and its result event agree.

use super::{NOW, Sqlite};
use crate::error::Error;
use crate::store::records::stored_count;
use crate::vendors::event::{Outcome, Status, Stream};
use rusqlite::params;
use std::time::Duration;

impl Sqlite {
    /// Appends one normalised event, already encoded as a JSON line.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn add_event(&self, run: i64, body: &str) -> Result<(), Error> {
        let added = self.connection.execute(
            &format!(
                "INSERT INTO event (run_id, seq, at, body) VALUES (?1, \
                 (SELECT COALESCE(MAX(seq), 0) + 1 FROM event WHERE run_id = ?1), {NOW}, ?2)"
            ),
            params![run, body],
        );
        added.map(|_| ()).map_err(|source| self.failure(source))
    }

    /// Appends one line exactly as the vendor wrote it.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn add_raw_line(
        &self,
        run: i64,
        stream: Stream,
        line: &str,
    ) -> Result<(), Error> {
        let added = self.connection.execute(
            &format!(
                "INSERT INTO raw_line (run_id, seq, at, stream, line) VALUES (?1, \
                 (SELECT COALESCE(MAX(seq), 0) + 1 FROM raw_line WHERE run_id = ?1), {NOW}, \
                 ?2, ?3)"
            ),
            params![run, stream.as_str(), line],
        );
        added.map(|_| ()).map_err(|source| self.failure(source))
    }

    /// Saves the session id and model as soon as the vendor tells them, so a
    /// run that is killed later can still be resumed.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn note_session(&self, run: i64, outcome: &Outcome) -> Result<(), Error> {
        let noted = self.connection.execute(
            "UPDATE run SET session_id = COALESCE(?2, session_id), model_reported = ?3, \
             native_session_ids = ?4 WHERE id = ?1",
            params![
                run,
                outcome.session_id,
                outcome.model,
                serde_json::json!(outcome.native_session_ids).to_string()
            ],
        );
        noted.map(|_| ()).map_err(|source| self.failure(source))
    }

    /// Closes a run's row with how it ended.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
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
            format!("{column} = CASE WHEN ?14 THEN ?{slot} ELSE {column} END")
        };
        let failure = |source| self.failure(source);
        let tx = self.connection.unchecked_transaction().map_err(failure)?;
        let finished = tx.execute(
            &format!(
                "UPDATE run SET ended_at = {NOW}, status = ?2, exit_code = ?3, \
                 duration_ms = ?4, session_id = COALESCE(?5, session_id), model_reported = ?6, final_message = ?7, \
                 cost_usd = ?8, interruption = ?15, native_session_ids = ?16, {}, {}, {}, {}, {}, \
                 tokens_from = CASE WHEN ?14 THEN 'end' ELSE tokens_from END WHERE id = ?1 AND status = 'running'",
                counted("tokens_input", 9),
                counted("tokens_output", 10),
                counted("tokens_cache_read", 11),
                counted("tokens_cache_write", 12),
                counted("tokens_reasoning", 13),
            ),
            params![
                run,
                status.as_str(),
                exit_code,
                duration_ms,
                outcome.session_id,
                outcome.model,
                outcome.final_message,
                outcome.cost_usd,
                stored_count(usage.input_tokens),
                stored_count(usage.output_tokens),
                stored_count(usage.cache_read_tokens),
                stored_count(usage.cache_write_tokens),
                stored_count(usage.reasoning_tokens),
                has_total,
                outcome.interruption.map(|reason| reason.as_str()),
                serde_json::json!(outcome.native_session_ids).to_string(),
            ],
        );
        if finished.map_err(failure)? == 1 {
            self.add_event(run, result)?;
        }
        tx.commit().map_err(failure)
    }
}
