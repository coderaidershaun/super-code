//! Provides the reading side of the run store, to support the commands that list,
//! show and follow runs so that they all see one shape of a run.

use rusqlite::{OptionalExtension, Row, params};

use super::Sqlite;
use crate::error::Error;
use crate::store::records::{Processes, RawLine, RunRecord};
use crate::store::{rows, watch};

/// A run's length when it is over, its age while it runs.
macro_rules! elapsed_ms {
    () => {
        "COALESCE(duration_ms, max(0, CAST((julianday(COALESCE(ended_at, \
         CASE WHEN status = 'running' THEN 'now' ELSE started_at END)) \
         - julianday(started_at)) * 86400000 AS INTEGER))) AS elapsed_ms"
    };
}
const RUN_COLUMNS: &str = concat!("*, ", elapsed_ms!());
/// How many characters of a final message a brief run keeps.
const BRIEF_MESSAGE: usize = 400;

impl Sqlite {
    pub(in crate::store) fn recent_updates(
        &self,
        runs: &[i64],
    ) -> Result<Vec<watch::Update>, Error> {
        // CROSS JOIN keeps the run list on the outside of the index lookup.
        let query = format!(
            "WITH recent AS (SELECT e.run_id, e.seq, e.at, \
             CASE WHEN json_valid(e.body) THEN e.body END AS body \
             FROM json_each(?1) r CROSS JOIN event e ON e.run_id = r.value \
             WHERE e.seq > (SELECT MAX(seq) FROM event WHERE run_id = r.value) - ?2) {}",
            watch::UPDATES,
        );
        self.rows(
            &query,
            params![serde_json::json!(runs).to_string(), watch::RECENT_EVENTS],
            |row| watch::update(row),
        )
    }

    pub(in crate::store) fn master_states(&self) -> Result<Vec<watch::MasterState>, Error> {
        self.rows("SELECT id, stopped, job_limit FROM master", &[], |row| {
            watch::master(row)
        })
    }

    pub(in crate::store) fn job_usage(
        &self,
        newest: i64,
    ) -> Result<Vec<(String, watch::JobUsage)>, Error> {
        let columns = watch::USAGE;
        let query = format!(
            "SELECT {columns}, MIN(started_at) AS started_at FROM run \
             WHERE job IS NOT NULL AND id <= ?1 GROUP BY job"
        );
        self.rows(&query, params![newest], |row| watch::usage(row))
    }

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

    /// Close a run after both processes have exited. Guard against a vendor
    /// registered between the read and the liveness check.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn close_abandoned_runs(&self) -> Result<(), Error> {
        let running = self.rows(
            "SELECT id, recorder_pid, vendor_pid, boot_id FROM run WHERE status = 'running'",
            &[],
            |row| {
                Ok(Processes {
                    run: row.get(0)?,
                    recorder: row.get(1)?,
                    vendor: row.get(2)?,
                    boot: row.get(3)?,
                })
            },
        )?;
        for row in running.into_iter().filter(Processes::abandoned) {
            self.connection.execute(
                "UPDATE run SET status = 'killed', \
                 duration_ms = max(0, CAST((julianday('now') - julianday(started_at)) * 86400000 AS INTEGER)), \
                 interruption = CASE WHEN EXISTS (SELECT 1 FROM master_job a JOIN master m ON m.id = a.master \
                     WHERE a.job = run.job AND m.stopped) THEN 'stopped' \
                     ELSE COALESCE(interruption, 'abandoned') END \
                 WHERE id = ?1 AND vendor_pid IS ?2 AND status = 'running'",
                params![row.run, row.vendor],
            ).map_err(|source| self.failure(source))?;
        }
        Ok(())
    }

    /// The newest runs first, at most `limit`, only those of `status` when given.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn runs(
        &self,
        status: Option<&str>,
        limit: u32,
    ) -> Result<Vec<RunRecord>, Error> {
        let query = format!(
            "SELECT {RUN_COLUMNS} FROM run WHERE (?1 IS NULL OR status = ?1) \
             ORDER BY id DESC LIMIT ?2"
        );
        self.rows(&query, params![status, limit], |row| rows::run(row))
    }

    /// A continuation may have a new caller or none. Follow both links
    /// back to each original parent, even after a recent continuation ends.
    pub(in crate::store) fn runs_in_brief(
        &self,
        limit: u32,
        include_live: bool,
    ) -> Result<Vec<RunRecord>, Error> {
        let query = format!(
            "WITH RECURSIVE recent AS (SELECT id, resumed_from FROM run ORDER BY id DESC LIMIT ?1), \
             linked(id) AS (SELECT id FROM run WHERE ?2 AND status = 'running' \
             UNION SELECT id FROM recent WHERE ?2 AND resumed_from IS NOT NULL \
             UNION SELECT prior.id FROM linked JOIN run turn ON turn.id = linked.id \
             JOIN run prior ON prior.id IN (turn.parent, turn.resumed_from) \
             WHERE prior.id < turn.id) \
             SELECT id, purpose, label, status, vendor, model, effort, config, config_file, \
             overridden, skills, skills_version, inexact, model_reported, session_id, native_session_ids, \
             resumed_from, exit_code, started_at, ended_at, duration_ms, tokens_input, \
             tokens_output, tokens_cache_read, tokens_cache_write, tokens_reasoning, \
             tokens_from, cost_usd, cwd, command, '' AS prompt, \
             substr(final_message, 1, {BRIEF_MESSAGE}) AS final_message, parent, \
             recorder_pid, job, packet, skills_read, step, skills_from, role, why, interruption, {} \
             FROM run WHERE id IN (SELECT id FROM recent UNION SELECT id FROM linked) \
             ORDER BY id DESC",
            elapsed_ms!()
        );
        self.rows(&query, params![limit, include_live], |row| rows::run(row))
    }

    /// Every run recorded for the packet whose folder is `packet`, oldest
    /// first: its orchestrator and every agent started under it.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn runs_of_packet(
        &self,
        job: &str,
        packet: &str,
    ) -> Result<Vec<RunRecord>, Error> {
        let query =
            format!("SELECT {RUN_COLUMNS} FROM run WHERE job = ?1 AND packet = ?2 ORDER BY id");
        self.rows(&query, params![job, packet], |row| rows::run(row))
    }

    /// The run with this id, or the newest run when `id` is `None`.
    ///
    /// # Errors
    /// [`Error::RunNotFound`] or [`Error::NoRuns`] when there is none,
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn run(&self, id: Option<i64>) -> Result<Option<RunRecord>, Error> {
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
    pub(in crate::store) fn events_after(
        &self,
        run: i64,
        after: i64,
    ) -> Result<Vec<(i64, String)>, Error> {
        let query = "SELECT seq, body FROM event WHERE run_id = ?1 AND seq > ?2 ORDER BY seq";
        self.rows(query, params![run, after], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
    }

    /// Every line the vendor wrote during `run`, in order.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn raw_lines(&self, run: i64) -> Result<Vec<RawLine>, Error> {
        let query = "SELECT seq, at, stream, line FROM raw_line WHERE run_id = ?1 ORDER BY seq";
        self.rows(query, params![run], |row| rows::raw_line(row))
    }
}
