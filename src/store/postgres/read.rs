//! Provides the reading side of the run store, to support the commands that list,
//! show and follow runs so that they all see one shape of a run.

use super::{Postgres, iso};
use crate::error::Error;
use crate::store::records::{RawLine, RunRecord, is_alive};
use crate::store::rows;

/// Every column of a run as [`rows::run`] reads it, with the run's length when
/// it is over, its age while it runs. `$prompt` and `$message` stand for how
/// the prompt and final message are read.
macro_rules! run_columns {
    ($prompt:literal, $message:literal) => {
        concat!(
            "id, purpose, label, status, vendor, model, effort, config, config_file, \
             overridden, skills, skills_version, inexact, model_reported, session_id, \
             resumed_from, exit_code, ",
            iso!("started_at"),
            " AS started_at, ",
            iso!("ended_at"),
            " AS ended_at, duration_ms, tokens_input, tokens_output, tokens_cache_read, \
             tokens_cache_write, tokens_reasoning, tokens_from, cost_usd, cwd, command, ",
            $prompt,
            " AS prompt, ",
            $message,
            " AS final_message, parent, recorder_pid, job, packet, skills_read, step, skills_from, \
             role, why, \
             COALESCE(duration_ms, (EXTRACT(EPOCH FROM now() - started_at) * 1000)::bigint) \
             AS elapsed_ms"
        )
    };
}
const RUN_COLUMNS: &str = run_columns!("prompt", "final_message");
/// A brief run: no prompt, and only the start of its final message.
const BRIEF_COLUMNS: &str = run_columns!("''", "left(final_message, 400)");

impl Postgres {
    /// Marks as killed each run that is still 'running' though its recorder
    /// process is gone: it was killed too hard to close its own row.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn close_abandoned_runs(&self) -> Result<(), Error> {
        let running = self.rows(
            "SELECT id, recorder_pid FROM run WHERE project = $1 AND status = 'running'",
            &[self.project()],
            |row| Ok((row.try_get::<_, i64>(0)?, row.try_get::<_, i64>(1)?)),
        )?;
        for (run, _) in running.into_iter().filter(|(_, pid)| !is_alive(*pid)) {
            self.execute(
                "UPDATE run SET status = 'killed' WHERE project = $1 AND id = $2 \
                 AND status = 'running'",
                &[self.project(), &run],
            )?;
        }
        Ok(())
    }

    /// The newest runs first, at most `limit`, only those of `status` when given.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn runs(&self, status: Option<&str>, limit: u32) -> Result<Vec<RunRecord>, Error> {
        let query = format!(
            "SELECT {RUN_COLUMNS} FROM run WHERE project = $1 \
             AND ($2::text IS NULL OR status = $2) ORDER BY id DESC LIMIT $3"
        );
        let limit = i64::from(limit);
        self.rows(&query, &[self.project(), &status, &limit], rows::run)
    }

    /// The newest runs first, at most `limit`, each without its prompt and
    /// with only the start of its final message: what a view that reads the
    /// store every few seconds needs, and no more.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn newest_runs_in_brief(&self, limit: u32) -> Result<Vec<RunRecord>, Error> {
        let query =
            format!("SELECT {BRIEF_COLUMNS} FROM run WHERE project = $1 ORDER BY id DESC LIMIT $2");
        self.rows(&query, &[self.project(), &i64::from(limit)], rows::run)
    }

    /// Every run recorded for the packet whose folder is `packet`, oldest
    /// first: its orchestrator and every agent started under it.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn runs_of_packet(&self, job: &str, packet: &str) -> Result<Vec<RunRecord>, Error> {
        let query = format!(
            "SELECT {RUN_COLUMNS} FROM run WHERE project = $1 AND job = $2 AND packet = $3 \
             ORDER BY id"
        );
        self.rows(&query, &[self.project(), &job, &packet], rows::run)
    }

    /// The run with this number, or the newest run when `id` is `None`.
    ///
    /// # Errors
    /// [`Error::RunNotFound`] or [`Error::NoRuns`] when there is none, and
    /// the errors of the store.
    pub fn run(&self, id: Option<i64>) -> Result<Option<RunRecord>, Error> {
        let query = format!(
            "SELECT {RUN_COLUMNS} FROM run WHERE project = $1 \
             AND ($2::bigint IS NULL OR id = $2) ORDER BY id DESC LIMIT 1"
        );
        self.optional(&query, &[self.project(), &id], rows::run)
    }

    /// The events of `run` after sequence number `after`, each with its number.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn events_after(&self, run: i64, after: i64) -> Result<Vec<(i64, String)>, Error> {
        self.rows(
            "SELECT seq, body::text FROM event WHERE project = $1 AND run_id = $2 \
             AND seq > $3 ORDER BY seq",
            &[self.project(), &run, &after],
            |row| Ok((row.try_get(0)?, row.try_get(1)?)),
        )
    }

    /// Every line the vendor wrote during `run`, in order.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn raw_lines(&self, run: i64) -> Result<Vec<RawLine>, Error> {
        let query = concat!(
            "SELECT seq, ",
            iso!("at"),
            " AS at, stream, line FROM raw_line WHERE project = $1 AND run_id = $2 ORDER BY seq"
        );
        self.rows(query, &[self.project(), &run], rows::raw_line)
    }
}
