//! Provides the reading side of the run store, to support the commands that list,
//! show and follow runs so that they all see one shape of a run.

use rusqlite::{OptionalExtension, Row, params};

use super::Sqlite;
use crate::error::Error;
use crate::store::records::{RawLine, RunRecord, is_alive};
use crate::store::rows;

/// A run's length when it is over, its age while it runs.
macro_rules! elapsed_ms {
    () => {
        "COALESCE(duration_ms, CAST((julianday('now') - julianday(started_at)) * 86400000 \
         AS INTEGER)) AS elapsed_ms"
    };
}
const RUN_COLUMNS: &str = concat!("*, ", elapsed_ms!());
/// How many characters of a final message a brief run keeps.
const BRIEF_MESSAGE: usize = 400;

impl Sqlite {
    pub(super) fn rows<T>(
        &self,
        sql: &str,
        values: &[&dyn rusqlite::ToSql],
        of: fn(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>, Error> {
        let rows = self.connection.prepare(sql).and_then(|mut statement| {
            let rows = statement.query_map(values, of)?;
            rows.collect::<rusqlite::Result<Vec<T>>>()
        });
        rows.map_err(|source| self.failure(source))
    }

    /// Marks as killed each run that is still 'running' though its recorder
    /// process is gone: it was killed too hard to close its own row.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn close_abandoned_runs(&self) -> Result<(), Error> {
        let abandoned = self.abandoned_runs();
        let closed = abandoned.and_then(|runs| {
            runs.iter().try_for_each(|run| {
                let update =
                    "UPDATE run SET status = 'killed' WHERE id = ?1 AND status = 'running'";
                self.connection.execute(update, params![run]).map(|_| ())
            })
        });
        closed.map_err(|source| self.failure(source))
    }

    fn abandoned_runs(&self) -> rusqlite::Result<Vec<i64>> {
        let mut statement = self
            .connection
            .prepare("SELECT id, recorder_pid FROM run WHERE status = 'running'")?;
        let running = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let running: Vec<(i64, i64)> = running.collect::<rusqlite::Result<_>>()?;
        let abandoned = running.into_iter().filter(|(_, pid)| !is_alive(*pid));
        Ok(abandoned.map(|(run, _)| run).collect())
    }

    /// The newest runs first, at most `limit`, only those of `status` when given.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn runs(&self, status: Option<&str>, limit: u32) -> Result<Vec<RunRecord>, Error> {
        let query = format!(
            "SELECT {RUN_COLUMNS} FROM run WHERE (?1 IS NULL OR status = ?1) \
             ORDER BY id DESC LIMIT ?2"
        );
        self.rows(&query, params![status, limit], |row| rows::run(row))
    }

    /// The newest runs first, at most `limit`, each without its prompt and
    /// with only the start of its final message: what a view that reads the
    /// store every few seconds needs, and no more.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn newest_runs_in_brief(&self, limit: u32) -> Result<Vec<RunRecord>, Error> {
        let query = format!(
            "SELECT id, purpose, label, status, vendor, model, effort, config, config_file, \
             overridden, skills, skills_version, inexact, model_reported, session_id, \
             resumed_from, exit_code, started_at, ended_at, duration_ms, tokens_input, \
             tokens_output, tokens_cache_read, tokens_cache_write, tokens_reasoning, \
             tokens_from, cost_usd, cwd, command, '' AS prompt, \
             substr(final_message, 1, {BRIEF_MESSAGE}) AS final_message, parent, \
             recorder_pid, job, packet, skills_read, step, skills_from, role, why, {} \
             FROM run \
             ORDER BY id DESC LIMIT ?1",
            elapsed_ms!()
        );
        self.rows(&query, params![limit], |row| rows::run(row))
    }

    /// Every run recorded for the packet whose folder is `packet`, oldest
    /// first: its orchestrator and every agent started under it.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn runs_of_packet(&self, job: &str, packet: &str) -> Result<Vec<RunRecord>, Error> {
        let query =
            format!("SELECT {RUN_COLUMNS} FROM run WHERE job = ?1 AND packet = ?2 ORDER BY id");
        self.rows(&query, params![job, packet], |row| rows::run(row))
    }

    /// The run with this id, or the newest run when `id` is `None`.
    ///
    /// # Errors
    /// [`Error::RunNotFound`] or [`Error::NoRuns`] when there is none,
    /// [`Error::Store`] if SQLite fails.
    pub fn run(&self, id: Option<i64>) -> Result<Option<RunRecord>, Error> {
        let query = format!(
            "SELECT {RUN_COLUMNS} FROM run WHERE (?1 IS NULL OR id = ?1) \
             ORDER BY id DESC LIMIT 1"
        );
        self.connection
            .query_row(&query, params![id], |row| rows::run(row))
            .optional()
            .map_err(|source| self.failure(source))
    }

    /// The events of `run` after sequence number `after`, each with its number.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn events_after(&self, run: i64, after: i64) -> Result<Vec<(i64, String)>, Error> {
        let query = "SELECT seq, body FROM event WHERE run_id = ?1 AND seq > ?2 ORDER BY seq";
        self.rows(query, params![run, after], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
    }

    /// Every line the vendor wrote during `run`, in order.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn raw_lines(&self, run: i64) -> Result<Vec<RawLine>, Error> {
        let query = "SELECT seq, at, stream, line FROM raw_line WHERE run_id = ?1 ORDER BY seq";
        self.rows(query, params![run], |row| rows::raw_line(row))
    }
}
