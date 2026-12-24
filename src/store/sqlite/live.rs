//! Provides the writes a run makes to its row while it goes, to support a live
//! view so that tokens and opened skills show before the run ends.

use rusqlite::{OptionalExtension, params};

use super::Sqlite;
use crate::error::Error;
use crate::store::lost::{self, Loss, STORE_LOST};
use crate::store::records::stored_count;
use crate::vendors::event::Usage;

impl Sqlite {
    pub(in crate::store) fn note_vendor(&self, run: i64, pid: i64) -> Result<bool, Error> {
        self.connection
            .execute(
                "UPDATE run SET vendor_pid = ?2 WHERE id = ?1 AND status = 'running'",
                params![run, pid],
            )
            .map(|rows| rows == 1)
            .map_err(|source| self.failure(source))
    }

    /// A recovered connection must see the stop, transcript and halt together.
    pub(in crate::store) fn record_losses(&self, losses: &[Loss]) -> Result<(), Error> {
        let failure = |source| self.failure(source);
        let tx = self.connection.unchecked_transaction().map_err(failure)?;
        let mut stopped = Vec::new();
        let mut cause = None;
        for loss in losses {
            if self.finish_lost(loss.run, loss.seconds, Some(loss))? {
                stopped.push(loss.run.to_string());
                cause = Some(loss.cause.as_str());
            }
        }
        if let Some(cause) = cause {
            self.raise_halt(STORE_LOST, &lost::reason(&stopped, cause), None)?;
        }
        tx.commit().map_err(failure)
    }

    /// Claim the row in the first write of the transaction. Another reader
    /// may have already swept an abandoned run or replayed the same note.
    fn finish_lost(&self, run: i64, seconds: f64, note: Option<&Loss>) -> Result<bool, Error> {
        let sql = format!(
            "UPDATE run SET status = 'killed', interruption = 'store_lost', \
             ended_at = max(started_at, strftime('%Y-%m-%dT%H:%M:%fZ', ?2, 'unixepoch')), \
             duration_ms = max(0, CAST(round((julianday(?2, 'unixepoch') - julianday(started_at)) * 86400000) AS INTEGER)), \
             session_id = COALESCE(?3, session_id), \
             tokens_input = COALESCE(?5, tokens_input), tokens_output = COALESCE(?6, tokens_output), \
             tokens_cache_read = COALESCE(?7, tokens_cache_read), tokens_cache_write = COALESCE(?8, tokens_cache_write), \
             tokens_reasoning = COALESCE(?9, tokens_reasoning), tokens_from = COALESCE(?10, tokens_from), \
             cost_usd = COALESCE(?11, cost_usd) \
             WHERE id = ?1 AND (status = 'running' OR (?4 AND status = 'killed' AND ended_at IS NULL)) \
             RETURNING {}",
            lost::RESULT_COLUMNS
        );
        let session = note.and_then(|loss| loss.session.as_deref());
        let (usage, source, cost) = note.map(Loss::spend).unwrap_or_default();
        let result = self
            .connection
            .query_row(
                &sql,
                params![
                    run,
                    seconds,
                    session,
                    note.is_some(),
                    stored_count(usage.input_tokens),
                    stored_count(usage.output_tokens),
                    stored_count(usage.cache_read_tokens),
                    stored_count(usage.cache_write_tokens),
                    stored_count(usage.reasoning_tokens),
                    source,
                    cost,
                ],
                |row| lost::result(row),
            )
            .optional()
            .map_err(|source| self.failure(source))?;
        let Some(result) = result else {
            if note.is_some() {
                self.connection
                    .query_row("SELECT id FROM run WHERE id = ?1", params![run], |_| Ok(()))
                    .map_err(|source| self.failure(source))?;
            }
            return Ok(false);
        };
        if let Some(note) = note {
            self.add_event(run, &note.event())?;
        }
        self.add_event(run, &result)?;
        Ok(true)
    }

    /// Notes the tokens summed so far from the vendor's report of each model
    /// call. A run that has ended keeps the counts it ended with.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn note_turns(&self, run: i64, usage: &Usage) -> Result<(), Error> {
        let noted = self.connection.execute(
            "UPDATE run SET tokens_input = ?2, tokens_output = ?3, tokens_cache_read = ?4, \
             tokens_cache_write = ?5, tokens_reasoning = ?6, tokens_from = 'turns' \
             WHERE id = ?1 AND status = 'running'",
            params![
                run,
                stored_count(usage.input_tokens),
                stored_count(usage.output_tokens),
                stored_count(usage.cache_read_tokens),
                stored_count(usage.cache_write_tokens),
                stored_count(usage.reasoning_tokens),
            ],
        );
        noted.map(|_| ()).map_err(|source| self.failure(source))
    }

    /// Notes every skill file a tool call of the agent has named so far, as
    /// `<skill>/<file>`.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn note_skills_read(
        &self,
        run: i64,
        files: &[String],
    ) -> Result<(), Error> {
        let files = serde_json::Value::from(files).to_string();
        let noted = self.connection.execute(
            "UPDATE run SET skills_read = ?2 WHERE id = ?1",
            params![run, files],
        );
        noted.map(|_| ()).map_err(|source| self.failure(source))
    }

    /// Marks a run that stopped at `seconds` since 1970 as killed, if it is
    /// still running.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn kill_lost_run(&self, run: i64, seconds: f64) -> Result<(), Error> {
        let failure = |source| self.failure(source);
        let tx = self.connection.unchecked_transaction().map_err(failure)?;
        self.finish_lost(run, seconds, None)?;
        tx.commit().map_err(failure)
    }
}
