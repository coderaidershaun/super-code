//! Provides Postgres transcript writes, to support replay after interruptions
//! so that each recorded outcome and its result event agree.

use super::{Param, Postgres};
use crate::error::Error;
use crate::store::records::stored_count;
use crate::store::transcript::{RESULT_COLUMNS, RunEnd, recorded, tally_update};
use crate::vendors::event::{Outcome, Status, Stream};
use std::sync::{Mutex, PoisonError};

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
        let sql = "UPDATE run SET session_id = COALESCE($3, session_id), model_reported = COALESCE($4, model_reported), \
                   native_session_ids = COALESCE(NULLIF($5, '[]'::jsonb), native_session_ids) \
                   WHERE project = $1 AND id = $2 AND status = 'running'";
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
        let sql = format!(
            "UPDATE run SET ended_at = clock_timestamp(), status = $3, exit_code = $4, duration_ms = $5, \
             session_id = COALESCE($6, session_id), model_reported = COALESCE($7, model_reported), \
             final_message = $8, cost_usd = $9, interruption = $16, \
             native_session_ids = COALESCE(NULLIF($17, '[]'::jsonb), native_session_ids), {} \
             WHERE project = $1 AND id = $2 AND status = 'running' RETURNING {RESULT_COLUMNS}",
            tally_update('$', 10),
        );
        self.call(|client| {
            let mut tx = client.transaction()?;
            let keys: [Param<'_>; 2] = [self.project(), &run];
            // The pause and the close serialize on this row. Master stops
            // instead update the owning master, so also lock it for reading.
            let Some(row) = tx.query_opt(
                "SELECT interruption, job FROM run WHERE project = $1 AND id = $2 \
                 AND status = 'running' FOR NO KEY UPDATE", &keys,
            )? else {
                let prior = tx.query_opt(
                    "SELECT r.status, e.body::text AS body FROM run r JOIN event e \
                     ON e.project = r.project AND e.run_id = r.id WHERE r.project = $1 AND r.id = $2 \
                     AND e.body->>'type' = 'result' ORDER BY e.seq DESC LIMIT 1", &keys,
                )?;
                return prior.as_ref().map(recorded).transpose().map(Option::flatten);
            };
            let requested: Option<String> = row.try_get(0)?;
            let job: Option<String> = row.try_get(1)?;
            let stopped = if let Some(job) = job {
                tx.query_opt(
                    "SELECT m.stopped FROM master_job j JOIN master m \
                     ON m.project = j.project AND m.id = j.master \
                     WHERE j.project = $1 AND j.job = $2 FOR SHARE OF m",
                    &[self.project(), &job],
                )?.map(|row| row.try_get::<_, bool>(0)).transpose()?.unwrap_or(false)
            } else {
                false
            };
            let terminal = end.resolve(requested.as_deref(), stopped);
            let values: [Param<'_>; 17] = [
                self.project(),
                &run,
                &terminal.status.as_str(),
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
                &source,
                &terminal.interruption.map(|reason| reason.as_str()),
                &serde_json::json!(outcome.native_session_ids),
            ];
            let row = tx.query_one(&sql, &values)?;
            let result = terminal.encode(&row)?;
            let append = "INSERT INTO event (project, run_id, seq, body) \
                          SELECT $1, $2, COALESCE(MAX(seq), 0) + 1, $3::text::json \
                          FROM event WHERE project = $1 AND run_id = $2";
            if tx.execute(append, &[self.project(), &run, &result])? != 1 {
                return Ok(None);
            }
            tx.commit()?;
            Ok(Some((terminal.status, result)))
        })
    }
}
