//! Provides the writes a run makes to its row while it goes, to support a live
//! view so that tokens and opened skills show before the run ends.

use serde_json::Value;

use super::{Param, Postgres};
use crate::error::Error;
use crate::store::lost::{self, Loss, STORE_LOST};
use crate::store::records::stored_count;
use crate::vendors::event::Usage;

impl Postgres {
    pub(in crate::store) fn note_vendor(&self, run: i64, pid: i64) -> Result<bool, Error> {
        self.execute(
            "UPDATE run SET vendor_pid = $3 WHERE project = $1 AND id = $2 AND status = 'running'",
            &[self.project(), &run, &pid],
        )
        .map(|rows| rows == 1)
    }

    /// A disconnect during commit can leave the client uncertain whether
    /// the transaction landed. Replaying the same note is harmless.
    pub(in crate::store) fn record_losses(&self, losses: &[Loss]) -> Result<(), Error> {
        self.call(|client| {
            let mut tx = client.transaction()?;
            let mut stopped = Vec::new();
            let mut cause = None;
            for loss in losses {
                if !self.finish_lost(&mut tx, loss.run, loss.seconds, Some(loss))? {
                    continue;
                }
                stopped.push(loss.run.to_string());
                cause = Some(loss.cause.as_str());
            }
            let Some(cause) = cause else {
                return tx.commit();
            };
            let reason = lost::reason(&stopped, cause);
            tx.execute(
                "INSERT INTO halt (project, code, message) SELECT $1, $2, $3 \
                 WHERE NOT EXISTS (SELECT 1 FROM halt WHERE project = $1 AND code = $2 AND message = $3)",
                &[self.project(), &STORE_LOST, &reason],
            )?;
            tx.commit()
        })
    }

    /// Only a pending note can refine an earlier abandonment. An already
    /// committed result wins even if the recorder never heard back.
    fn finish_lost(
        &self,
        tx: &mut postgres::Transaction<'_>,
        run: i64,
        seconds: f64,
        note: Option<&Loss>,
    ) -> Result<bool, postgres::Error> {
        let sql = format!(
            "UPDATE run SET status = 'killed', interruption = 'store_lost', \
             ended_at = GREATEST(started_at, to_timestamp($3)), \
             duration_ms = GREATEST(0, (EXTRACT(EPOCH FROM to_timestamp($3) - started_at) * 1000)::bigint), \
             session_id = COALESCE($4, session_id), \
             tokens_input = COALESCE($6, tokens_input), tokens_output = COALESCE($7, tokens_output), \
             tokens_cache_read = COALESCE($8, tokens_cache_read), tokens_cache_write = COALESCE($9, tokens_cache_write), \
             tokens_reasoning = COALESCE($10, tokens_reasoning), tokens_from = COALESCE($11, tokens_from), \
             cost_usd = COALESCE($12, cost_usd) \
             WHERE project = $1 AND id = $2 AND (status = 'running' \
             OR ($5 AND status = 'killed' AND ended_at IS NULL)) RETURNING {}",
            lost::RESULT_COLUMNS
        );
        let session = note.and_then(|loss| loss.session.as_deref());
        let (usage, source, cost) = note.map(Loss::spend).unwrap_or_default();
        let Some(row) = tx.query_opt(
            &sql,
            &[
                self.project(),
                &run,
                &seconds,
                &session,
                &note.is_some(),
                &stored_count(usage.input_tokens),
                &stored_count(usage.output_tokens),
                &stored_count(usage.cache_read_tokens),
                &stored_count(usage.cache_write_tokens),
                &stored_count(usage.reasoning_tokens),
                &source,
                &cost,
            ],
        )?
        else {
            // Keep a note for a missing row when a database is being restored.
            if note.is_some() {
                tx.query_one(
                    "SELECT id FROM run WHERE project = $1 AND id = $2",
                    &[self.project(), &run],
                )?;
            }
            return Ok(false);
        };
        let append = "INSERT INTO event (project, run_id, seq, body) \
                      SELECT $1, $2, COALESCE(MAX(seq), 0) + 1, $3::text::json \
                      FROM event WHERE project = $1 AND run_id = $2";
        if let Some(note) = note {
            tx.execute(append, &[self.project(), &run, &note.event()])?;
        }
        tx.execute(append, &[self.project(), &run, &lost::result(&row)?])?;
        Ok(true)
    }

    /// Notes the tokens summed so far from the vendor's report of each model
    /// call. A run that has ended keeps the counts it ended with.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn note_turns(&self, run: i64, usage: &Usage) -> Result<(), Error> {
        let sql = "UPDATE run SET tokens_input = $3, tokens_output = $4, \
                   tokens_cache_read = $5, tokens_cache_write = $6, tokens_reasoning = $7, \
                   tokens_from = 'turns' WHERE project = $1 AND id = $2 AND status = 'running'";
        let values: [Param<'_>; 7] = [
            self.project(),
            &run,
            &stored_count(usage.input_tokens),
            &stored_count(usage.output_tokens),
            &stored_count(usage.cache_read_tokens),
            &stored_count(usage.cache_write_tokens),
            &stored_count(usage.reasoning_tokens),
        ];
        self.execute(sql, &values).map(|_| ())
    }

    /// Notes every skill file a tool call of the agent has named so far, as
    /// `<skill>/<file>`.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn note_skills_read(
        &self,
        run: i64,
        files: &[String],
    ) -> Result<(), Error> {
        let files = Value::from(files);
        let sql = "UPDATE run SET skills_read = $3 WHERE project = $1 AND id = $2";
        self.execute(sql, &[self.project(), &run, &files])
            .map(|_| ())
    }

    /// Marks a run that stopped at `seconds` since 1970 as killed, if it is
    /// still running.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn kill_lost_run(&self, run: i64, seconds: f64) -> Result<(), Error> {
        self.call(|client| {
            let mut tx = client.transaction()?;
            self.finish_lost(&mut tx, run, seconds, None)?;
            tx.commit()
        })
    }
}
