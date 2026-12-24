//! Provides the reading side of the run store, to support the commands that list,
//! show and follow runs so that they all see one shape of a run.

use super::{Postgres, iso};
use crate::error::Error;
use crate::store::records::{Processes, RawLine, RunRecord};
use crate::store::{rows, watch};

/// Every column of a run as [`rows::run`] reads it, with the run's length when
/// it is over, its age while it runs. `$prompt` and `$message` stand for how
/// the prompt and final message are read.
macro_rules! run_columns {
    ($prompt:literal, $message:literal) => {
        concat!(
            "id, purpose, label, status, vendor, model, effort, config, config_file, \
             overridden, skills, skills_version, inexact, model_reported, session_id, native_session_ids, \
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
             role, why, interruption, \
             COALESCE(duration_ms, GREATEST(0, (EXTRACT(EPOCH FROM COALESCE(ended_at, \
             CASE WHEN status = 'running' THEN now() ELSE started_at END) \
             - started_at) * 1000)::bigint)) AS elapsed_ms"
        )
    };
}
const RUN_COLUMNS: &str = run_columns!("prompt", "final_message");
/// A brief run: no prompt, and only the start of its final message.
const BRIEF_COLUMNS: &str = run_columns!("''", "left(final_message, 400)");

impl Postgres {
    pub(in crate::store) fn recent_updates(
        &self,
        runs: &[i64],
    ) -> Result<Vec<watch::Update>, Error> {
        // JSON can store escaped NULs that the text extraction operator rejects.
        let query = format!(
            "WITH recent AS (SELECT run_id, seq, {} AS at, \
             CASE WHEN strpos(body::text, '\\u0000') = 0 THEN body END AS body \
             FROM unnest($2::bigint[]) AS r(id) CROSS JOIN LATERAL (\
                 SELECT run_id, seq, at, body FROM event WHERE project = $1 AND run_id = r.id \
                 ORDER BY seq DESC LIMIT $3) tail) {}",
            iso!("at"),
            watch::UPDATES,
        );
        self.rows(
            &query,
            &[self.project(), &runs, &watch::RECENT_EVENTS],
            watch::update,
        )
    }

    pub(in crate::store) fn master_states(&self) -> Result<Vec<watch::MasterState>, Error> {
        self.rows(
            "SELECT id, stopped, job_limit FROM master WHERE project = $1",
            &[self.project()],
            watch::master,
        )
    }

    pub(in crate::store) fn job_usage(
        &self,
        newest: i64,
    ) -> Result<Vec<(String, watch::JobUsage)>, Error> {
        let columns = watch::USAGE;
        let started = iso!("MIN(started_at)");
        let query = format!(
            "SELECT {columns}, {started} AS started_at FROM run \
             WHERE project = $1 AND job IS NOT NULL AND id <= $2 GROUP BY job"
        );
        self.rows(&query, &[self.project(), &newest], watch::usage)
    }

    /// Close a run after both processes have exited. Guard against a vendor
    /// registered between the read and the liveness check.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn close_abandoned_runs(&self) -> Result<(), Error> {
        let running = self.rows(
            "SELECT id, recorder_pid, vendor_pid, boot_id FROM run WHERE project = $1 AND status = 'running'",
            &[self.project()],
            |row| Ok(Processes {
                run: row.try_get(0)?, recorder: row.try_get(1)?, vendor: row.try_get(2)?, boot: row.try_get(3)?,
            }),
        )?;
        for row in running.into_iter().filter(Processes::abandoned) {
            self.execute(
                "UPDATE run SET status = 'killed', \
                 duration_ms = GREATEST(0, (EXTRACT(EPOCH FROM now() - started_at) * 1000)::bigint), \
                 interruption = CASE WHEN EXISTS (SELECT 1 FROM master_job a JOIN master m \
                     ON m.project = a.project AND m.id = a.master WHERE a.project = $1 AND a.job = run.job \
                     AND m.stopped) THEN 'stopped' ELSE COALESCE(interruption, 'abandoned') END \
                 WHERE project = $1 AND id = $2 \
                 AND vendor_pid IS NOT DISTINCT FROM $3 AND status = 'running'",
                &[self.project(), &row.run, &row.vendor],
            )?;
        }
        Ok(())
    }

    /// The newest runs first, at most `limit`, only those of `status` when given.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn runs(
        &self,
        status: Option<&str>,
        limit: u32,
    ) -> Result<Vec<RunRecord>, Error> {
        let query = format!(
            "SELECT {RUN_COLUMNS} FROM run WHERE project = $1 \
             AND ($2::text IS NULL OR status = $2) ORDER BY id DESC LIMIT $3"
        );
        let limit = i64::from(limit);
        self.rows(&query, &[self.project(), &status, &limit], rows::run)
    }

    /// A continuation may have a new caller or none. Follow both links
    /// back to each original parent, even after a recent continuation ends.
    pub(in crate::store) fn runs_in_brief(
        &self,
        limit: u32,
        include_live: bool,
    ) -> Result<Vec<RunRecord>, Error> {
        let query = format!(
            "WITH RECURSIVE recent AS (SELECT id, resumed_from FROM run WHERE project = $1 ORDER BY id DESC LIMIT $2), \
             linked(id) AS (SELECT id FROM run WHERE project = $1 AND $3 AND status = 'running' \
             UNION SELECT id FROM recent WHERE $3 AND resumed_from IS NOT NULL \
             UNION SELECT prior.id FROM linked JOIN run turn ON turn.id = linked.id AND turn.project = $1 \
             JOIN run prior ON prior.id IN (turn.parent, turn.resumed_from) AND prior.project = $1 \
             WHERE prior.id < turn.id) \
             SELECT {BRIEF_COLUMNS} FROM run WHERE project = $1 \
             AND id IN (SELECT id FROM recent UNION SELECT id FROM linked) ORDER BY id DESC"
        );
        self.rows(
            &query,
            &[self.project(), &i64::from(limit), &include_live],
            rows::run,
        )
    }

    /// Every run recorded for the packet whose folder is `packet`, oldest
    /// first: its orchestrator and every agent started under it.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn runs_of_packet(
        &self,
        job: &str,
        packet: &str,
    ) -> Result<Vec<RunRecord>, Error> {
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
    pub(in crate::store) fn run(&self, id: Option<i64>) -> Result<Option<RunRecord>, Error> {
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
    pub(in crate::store) fn events_after(
        &self,
        run: i64,
        after: i64,
    ) -> Result<Vec<(i64, String)>, Error> {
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
    pub(in crate::store) fn raw_lines(&self, run: i64) -> Result<Vec<RawLine>, Error> {
        let query = concat!(
            "SELECT seq, ",
            iso!("at"),
            " AS at, stream, line FROM raw_line WHERE project = $1 AND run_id = $2 ORDER BY seq"
        );
        self.rows(query, &[self.project(), &run], rows::raw_line)
    }
}
