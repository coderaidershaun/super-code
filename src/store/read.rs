//! Provides the reading side of the run store, to support the commands that list,
//! show and follow runs so that they all see one shape of a run.

use std::process::{Command, Stdio};

use postgres::Row;
use serde::Serialize;
use serde_json::Value;

use super::{Store, iso};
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

/// Every column of a run as [`run_of`] reads it, with the run's length when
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
            " AS final_message, parent, job, packet, skills_read, step, \
             COALESCE(duration_ms, (EXTRACT(EPOCH FROM now() - started_at) * 1000)::bigint) \
             AS elapsed_ms"
        )
    };
}
const RUN_COLUMNS: &str = run_columns!("prompt", "final_message");
/// A brief run: no prompt, and only the start of its final message.
const BRIEF_COLUMNS: &str = run_columns!("''", "left(final_message, 400)");

fn run_of(row: &Row) -> Result<RunRecord, postgres::Error> {
    let command: Value = row.try_get("command")?;
    let skills: Value = row.try_get("skills")?;
    let skills_read: Option<Value> = row.try_get("skills_read")?;
    let strings = |value: Value| serde_json::from_value(value).unwrap_or_default();
    Ok(RunRecord {
        run: row.try_get("id")?,
        purpose: row.try_get("purpose")?,
        label: row.try_get("label")?,
        status: row.try_get("status")?,
        vendor: row.try_get("vendor")?,
        model: row.try_get("model")?,
        effort: row.try_get("effort")?,
        config: row.try_get("config")?,
        config_file: row.try_get("config_file")?,
        overridden: row.try_get("overridden")?,
        skills: strings(skills),
        skills_version: row.try_get("skills_version")?,
        inexact: row.try_get("inexact")?,
        model_reported: row.try_get("model_reported")?,
        session_id: row.try_get("session_id")?,
        resumed_from: row.try_get("resumed_from")?,
        exit_code: row.try_get("exit_code")?,
        started_at: row.try_get("started_at")?,
        ended_at: row.try_get("ended_at")?,
        duration_ms: row.try_get("duration_ms")?,
        elapsed_ms: row.try_get("elapsed_ms")?,
        tokens_input: row.try_get("tokens_input")?,
        tokens_output: row.try_get("tokens_output")?,
        tokens_cache_read: row.try_get("tokens_cache_read")?,
        tokens_cache_write: row.try_get("tokens_cache_write")?,
        tokens_reasoning: row.try_get("tokens_reasoning")?,
        tokens_from: row.try_get("tokens_from")?,
        cost_usd: row.try_get("cost_usd")?,
        cwd: row.try_get("cwd")?,
        command: strings(command),
        prompt: row.try_get("prompt")?,
        final_message: row.try_get("final_message")?,
        parent: row.try_get("parent")?,
        job: row.try_get("job")?,
        packet: row.try_get("packet")?,
        step: row.try_get("step")?,
        skills_read: skills_read.map(strings).unwrap_or_default(),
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

    /// The newest runs first, at most `limit`, only those of `vendor` and
    /// `status` when given.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn runs(
        &self,
        vendor: Option<&str>,
        status: Option<&str>,
        limit: u32,
    ) -> Result<Vec<RunRecord>, Error> {
        let query = format!(
            "SELECT {RUN_COLUMNS} FROM run WHERE project = $1 \
             AND ($2::text IS NULL OR vendor = $2) AND ($3::text IS NULL OR status = $3) \
             ORDER BY id DESC LIMIT $4"
        );
        let limit = i64::from(limit);
        self.rows(&query, &[self.project(), &vendor, &status, &limit], run_of)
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
        self.rows(&query, &[self.project(), &i64::from(limit)], run_of)
    }

    /// Every run recorded for the packet whose folder is `packet`, oldest
    /// first: its orchestrator and every agent started under it.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn runs_of_packet(&self, packet: &str) -> Result<Vec<RunRecord>, Error> {
        let query =
            format!("SELECT {RUN_COLUMNS} FROM run WHERE project = $1 AND packet = $2 ORDER BY id");
        self.rows(&query, &[self.project(), &packet], run_of)
    }

    /// The run with this number, or the newest run when `id` is `None`.
    ///
    /// # Errors
    /// [`Error::RunNotFound`] or [`Error::NoRuns`] when there is none, and
    /// the errors of the store.
    pub fn run(&self, id: Option<i64>) -> Result<RunRecord, Error> {
        let query = format!(
            "SELECT {RUN_COLUMNS} FROM run WHERE project = $1 \
             AND ($2::bigint IS NULL OR id = $2) ORDER BY id DESC LIMIT 1"
        );
        match (self.optional(&query, &[self.project(), &id], run_of)?, id) {
            (Some(run), _) => Ok(run),
            (None, Some(run)) => Err(Error::RunNotFound {
                run,
                store: self.describe(),
            }),
            (None, None) => Err(Error::NoRuns {
                store: self.describe(),
            }),
        }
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
            ", stream, line FROM raw_line WHERE project = $1 AND run_id = $2 ORDER BY seq"
        );
        self.rows(query, &[self.project(), &run], |row| {
            Ok(RawLine {
                seq: row.try_get(0)?,
                at: row.try_get(1)?,
                stream: row.try_get(2)?,
                line: row.try_get(3)?,
            })
        })
    }
}
