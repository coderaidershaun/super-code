//! Provides the reading side of the run store, to support the commands that list,
//! show and follow runs so that they all see one shape of a run.

use std::process::{Command, Stdio};

use rusqlite::{Row, params};
use serde::Serialize;
use serde_json::Value;

use super::Store;
use crate::error::Error;

/// One run as the store holds it.
#[derive(Serialize, Debug)]
pub struct RunRecord {
    pub run: i64,
    pub purpose: String,
    pub label: Option<String>,
    pub status: String,
    pub vendor: String,
    pub model: String,
    pub effort: String,
    pub config: String,
    pub config_file: String,
    /// The overridden fields with the config's own values.
    pub overridden: Option<Value>,
    pub skills: Vec<String>,
    pub skills_version: Option<String>,
    pub inexact: Option<String>,
    pub model_reported: Option<String>,
    pub session_id: Option<String>,
    pub resumed_from: Option<i64>,
    pub exit_code: Option<i32>,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub duration_ms: Option<i64>,
    /// The run's length when it is over, its age while it runs.
    pub elapsed_ms: i64,
    pub tokens_input: Option<i64>,
    pub tokens_output: Option<i64>,
    pub tokens_cache_read: Option<i64>,
    pub tokens_cache_write: Option<i64>,
    pub tokens_reasoning: Option<i64>,
    /// `turns` while the counts are summed from each model call as the run
    /// goes, `end` once they are the vendor's own total; `None` with no count.
    pub tokens_from: Option<String>,
    pub cost_usd: Option<f64>,
    pub cwd: String,
    pub command: Vec<String>,
    pub prompt: String,
    pub final_message: Option<String>,
    pub parent: Option<i64>,
    pub job: Option<String>,
    pub packet: Option<String>,
    /// The skill files a tool call of the agent named, as `<skill>/<file>`.
    pub skills_read: Vec<String>,
    /// The step of the workflow a decision belongs to.
    pub step: Option<String>,
}

/// One line exactly as a vendor wrote it.
#[derive(Serialize, Debug)]
pub struct RawLine {
    pub seq: i64,
    pub at: String,
    pub stream: String,
    pub line: String,
}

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

fn run_of(row: &Row<'_>) -> rusqlite::Result<RunRecord> {
    // These columns are written as JSON.
    let command: String = row.get("command")?;
    let skills: String = row.get("skills")?;
    let overridden: Option<String> = row.get("overridden")?;
    let skills_read: Option<String> = row.get("skills_read")?;
    Ok(RunRecord {
        run: row.get("id")?,
        purpose: row.get("purpose")?,
        label: row.get("label")?,
        status: row.get("status")?,
        vendor: row.get("vendor")?,
        model: row.get("model")?,
        effort: row.get("effort")?,
        config: row.get("config")?,
        config_file: row.get("config_file")?,
        overridden: overridden.and_then(|text| serde_json::from_str(&text).ok()),
        skills: serde_json::from_str(&skills).unwrap_or_default(),
        skills_version: row.get("skills_version")?,
        inexact: row.get("inexact")?,
        model_reported: row.get("model_reported")?,
        session_id: row.get("session_id")?,
        resumed_from: row.get("resumed_from")?,
        exit_code: row.get("exit_code")?,
        started_at: row.get("started_at")?,
        ended_at: row.get("ended_at")?,
        duration_ms: row.get("duration_ms")?,
        elapsed_ms: row.get("elapsed_ms")?,
        tokens_input: row.get("tokens_input")?,
        tokens_output: row.get("tokens_output")?,
        tokens_cache_read: row.get("tokens_cache_read")?,
        tokens_cache_write: row.get("tokens_cache_write")?,
        tokens_reasoning: row.get("tokens_reasoning")?,
        tokens_from: row.get("tokens_from")?,
        cost_usd: row.get("cost_usd")?,
        cwd: row.get("cwd")?,
        command: serde_json::from_str(&command).unwrap_or_default(),
        prompt: row.get("prompt")?,
        final_message: row.get("final_message")?,
        parent: row.get("parent")?,
        job: row.get("job")?,
        packet: row.get("packet")?,
        step: row.get("step")?,
        skills_read: skills_read
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default(),
    })
}

/// True while process `pid` exists. `kill -0` sends no signal; it only asks.
fn is_alive(pid: i64) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

impl Store {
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

    /// The newest runs first, at most `limit`, only those of `vendor` and
    /// `status` when given.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn runs(
        &self,
        vendor: Option<&str>,
        status: Option<&str>,
        limit: u32,
    ) -> Result<Vec<RunRecord>, Error> {
        let query = format!(
            "SELECT {RUN_COLUMNS} FROM run WHERE (?1 IS NULL OR vendor = ?1) \
             AND (?2 IS NULL OR status = ?2) ORDER BY id DESC LIMIT ?3"
        );
        let runs = self.connection.prepare(&query).and_then(|mut statement| {
            let rows = statement.query_map(params![vendor, status, limit], run_of)?;
            rows.collect::<rusqlite::Result<Vec<RunRecord>>>()
        });
        runs.map_err(|source| self.failure(source))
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
             substr(final_message, 1, {BRIEF_MESSAGE}) AS final_message, parent, job, packet, \
             skills_read, step, {} FROM run ORDER BY id DESC LIMIT ?1",
            elapsed_ms!()
        );
        let runs = self.connection.prepare(&query).and_then(|mut statement| {
            let rows = statement.query_map(params![limit], run_of)?;
            rows.collect::<rusqlite::Result<Vec<RunRecord>>>()
        });
        runs.map_err(|source| self.failure(source))
    }

    /// Every run recorded for `job`, oldest first.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn runs_of_job(&self, job: &str) -> Result<Vec<RunRecord>, Error> {
        self.runs_with("job", job)
    }

    /// Every run recorded for the packet whose folder is `packet`, oldest
    /// first: its orchestrator and every agent started under it.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn runs_of_packet(&self, packet: &str) -> Result<Vec<RunRecord>, Error> {
        self.runs_with("packet", packet)
    }

    fn runs_with(&self, column: &'static str, value: &str) -> Result<Vec<RunRecord>, Error> {
        let query = format!("SELECT {RUN_COLUMNS} FROM run WHERE {column} = ?1 ORDER BY id");
        let runs = self.connection.prepare(&query).and_then(|mut statement| {
            let rows = statement.query_map(params![value], run_of)?;
            rows.collect::<rusqlite::Result<Vec<RunRecord>>>()
        });
        runs.map_err(|source| self.failure(source))
    }

    /// The run with this id, or the newest run when `id` is `None`.
    ///
    /// # Errors
    /// [`Error::RunNotFound`] or [`Error::NoRuns`] when there is none,
    /// [`Error::Store`] if SQLite fails.
    pub fn run(&self, id: Option<i64>) -> Result<RunRecord, Error> {
        let query = format!(
            "SELECT {RUN_COLUMNS} FROM run WHERE (?1 IS NULL OR id = ?1) \
             ORDER BY id DESC LIMIT 1"
        );
        let found = self.connection.query_row(&query, params![id], run_of);
        match (found, id) {
            (Ok(run), _) => Ok(run),
            (Err(rusqlite::Error::QueryReturnedNoRows), Some(run)) => Err(Error::RunNotFound {
                run,
                store: self.path.clone(),
            }),
            (Err(rusqlite::Error::QueryReturnedNoRows), None) => Err(Error::NoRuns {
                store: self.path.clone(),
            }),
            (Err(source), _) => Err(self.failure(source)),
        }
    }

    /// The events of `run` after sequence number `after`, each with its number.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn events_after(&self, run: i64, after: i64) -> Result<Vec<(i64, String)>, Error> {
        let query = "SELECT seq, body FROM event WHERE run_id = ?1 AND seq > ?2 ORDER BY seq";
        let events = self.connection.prepare(query).and_then(|mut statement| {
            let rows =
                statement.query_map(params![run, after], |row| Ok((row.get(0)?, row.get(1)?)))?;
            rows.collect::<rusqlite::Result<Vec<(i64, String)>>>()
        });
        events.map_err(|source| self.failure(source))
    }

    /// Every line the vendor wrote during `run`, in order.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn raw_lines(&self, run: i64) -> Result<Vec<RawLine>, Error> {
        let query = "SELECT seq, at, stream, line FROM raw_line WHERE run_id = ?1 ORDER BY seq";
        let lines = self.connection.prepare(query).and_then(|mut statement| {
            let rows = statement.query_map(params![run], |row| {
                Ok(RawLine {
                    seq: row.get(0)?,
                    at: row.get(1)?,
                    stream: row.get(2)?,
                    line: row.get(3)?,
                })
            })?;
            rows.collect::<rusqlite::Result<Vec<RawLine>>>()
        });
        lines.map_err(|source| self.failure(source))
    }
}
