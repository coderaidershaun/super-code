//! Provides Sqlite transcript writes, to support replay after interruptions
//! so that each recorded outcome and its result event agree.

use super::{NOW, Sqlite};
use crate::error::Error;
use crate::store::records::stored_count;
use crate::store::transcript::{RESULT_COLUMNS, RunEnd, recorded, tally_update};
use crate::vendors::event::{Outcome, Status, Stream};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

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
        if added.map_err(|source| self.failure(source))? != 1 {
            return Err(Error::CheckRefused {
                reason: format!("run {run} did not record its event"),
            });
        }
        Ok(())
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
            "UPDATE run SET session_id = COALESCE(?2, session_id), model_reported = COALESCE(?3, model_reported), \
             native_session_ids = COALESCE(NULLIF(?4, '[]'), native_session_ids) WHERE id = ?1 AND status = 'running'",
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
        end: &RunEnd<'_>,
    ) -> Result<Option<(Status, String)>, Error> {
        let RunEnd {
            run,
            exit_code,
            duration,
            outcome,
            ..
        } = *end;
        let (usage, source) = outcome.counts();
        let duration_ms = i64::try_from(duration.as_millis()).unwrap_or(i64::MAX);
        let failure = |source| self.failure(source);
        // Take the writer lock before looking for a concurrent pause.
        let tx = Transaction::new_unchecked(&self.connection, TransactionBehavior::Immediate)
            .map_err(failure)?;
        let pause = tx
            .query_row(
                "SELECT interruption, EXISTS (SELECT 1 FROM master_job j \
             JOIN master m ON m.id = j.master WHERE j.job = r.job AND m.stopped) \
             FROM run r WHERE id = ?1 AND status = 'running'",
                [run],
                |row| Ok((row.get::<_, Option<String>>(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(failure)?;
        let Some((requested, stopped)) = pause else {
            return tx.query_row(
                "SELECT r.status, e.body FROM run r JOIN event e ON e.run_id = r.id \
                 WHERE r.id = ?1 AND json_extract(e.body, '$.type') = 'result' ORDER BY e.seq DESC LIMIT 1",
                [run],
                |row| recorded(row),
            ).optional().map(Option::flatten).map_err(failure);
        };
        let terminal = end.resolve(requested.as_deref(), stopped);
        let result = tx.query_row(
            &format!(
                "UPDATE run SET ended_at = {NOW}, status = ?2, exit_code = ?3, \
                 duration_ms = ?4, session_id = COALESCE(?5, session_id), model_reported = COALESCE(?6, model_reported), \
                 final_message = ?7, cost_usd = ?8, interruption = ?15, \
                 native_session_ids = COALESCE(NULLIF(?16, '[]'), native_session_ids), {} \
                 WHERE id = ?1 AND status = 'running' RETURNING {RESULT_COLUMNS}",
                tally_update('?', 9),
            ),
            params![
                run,
                terminal.status.as_str(),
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
                source,
                terminal.interruption.map(|reason| reason.as_str()),
                serde_json::json!(outcome.native_session_ids).to_string(),
            ],
            |row| terminal.encode(row),
        ).map_err(failure)?;
        self.add_event(run, &result)?;
        tx.commit().map_err(failure)?;
        Ok(Some((terminal.status, result)))
    }
}
