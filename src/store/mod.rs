//! Provides the Postgres record of every run, to support watching and resuming
//! sub-agents so that a run leaves its row and events even when it is killed.

mod clean;
mod endpoint;
mod halt;
mod live;
mod lost;
mod migrate;
mod packets;
pub mod place;
mod read;

use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use postgres::Client;
use postgres::types::ToSql;
use serde_json::Value;

use crate::error::Error;
use crate::vendors::event::{Outcome, Status, Stream};

pub use clean::{CleanStep, NewCleanStep};
pub use endpoint::Endpoint;
pub use halt::OpenHalt;
pub use packets::{CheckRecord, JobField, JobRecord, NewCheck, PacketField, PacketRecord};
pub use place::Place;
pub use read::{RawLine, RunRecord};

/// A timestamp as the store's readers print it, `2026-01-31T09:05:00.123Z`.
macro_rules! iso {
    ($column:literal) => {
        concat!(
            "to_char(",
            $column,
            " AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')"
        )
    };
}
pub(crate) use iso;

/// How long a lost connection is tried again before the store counts as
/// unreachable: long enough for a server to restart, short enough that an
/// agent does not work on long unrecorded.
const RECONNECT_FOR: Duration = Duration::from_secs(10);
const RECONNECT_PAUSE: Duration = Duration::from_millis(500);

/// What is known about a run when it starts.
pub struct NewRun<'a> {
    pub purpose: &'a str,
    pub label: Option<&'a str>,
    pub config: &'a str,
    pub config_file: &'a str,
    /// The overridden fields with the config's values, as a JSON object.
    pub overridden: Option<Value>,
    pub skills: &'a [String],
    pub skills_version: Option<&'a str>,
    pub vendor: &'a str,
    pub model: &'a str,
    pub effort: &'a str,
    pub inexact: Option<&'a str>,
    pub prompt: &'a str,
    pub cwd: &'a str,
    pub command: &'a [String],
    pub resumed_from: Option<i64>,
    /// The run whose agent started this one.
    pub parent: Option<i64>,
    /// The step of the workflow a decision belongs to.
    pub step: Option<&'a str>,
    /// The job and packet the run works for.
    pub job: Option<&'a str>,
    pub packet: Option<&'a str>,
}

/// A count too large for a bigint is stored as the largest.
fn stored_count(count: Option<u64>) -> Option<i64> {
    count.map(|count| i64::try_from(count).unwrap_or(i64::MAX))
}

/// One parameter of a statement.
type Param<'a> = &'a (dyn ToSql + Sync);

/// One project's records in one database, over one connection that the
/// process holds until it ends.
pub struct Store {
    client: Mutex<Client>,
    endpoint: Endpoint,
    place: Place,
}

impl Store {
    /// Connects, brings the tables up to date, and records the project.
    ///
    /// # Errors
    /// [`Error::DatabaseUrl`] for a URL that cannot be read,
    /// [`Error::StoreUnreachable`] when the server cannot be reached, and
    /// [`Error::StoreSetup`] or [`Error::Store`] when the tables cannot be made.
    pub fn open(place: Place) -> Result<Store, Error> {
        let endpoint =
            Endpoint::parse(&place.url).map_err(|reason| Error::DatabaseUrl { reason })?;
        let mut client = endpoint.connect().map_err(|lost| Error::StoreUnreachable {
            endpoint: endpoint.shown().to_owned(),
            cause: lost.cause,
        })?;
        migrate::migrate(&mut client, endpoint.shown())?;
        let store = Store {
            client: Mutex::new(client),
            endpoint,
            place,
        };
        store.execute(
            "INSERT INTO project (id, name) VALUES ($1, $2) \
             ON CONFLICT (id) DO UPDATE SET name = EXCLUDED.name \
             WHERE project.name <> EXCLUDED.name",
            &[&store.place.id, &store.place.name],
        )?;
        lost::record_lost_runs(&store)?;
        Ok(store)
    }

    /// The project's `.super-code` folder.
    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.place.folder
    }

    /// The database as a person reads it, with no password.
    #[must_use]
    pub fn endpoint(&self) -> &str {
        self.endpoint.shown()
    }

    /// The name of the project's folder, as the records name the project.
    #[must_use]
    pub fn project_name(&self) -> &str {
        &self.place.name
    }

    /// Where these records are, for a message: `project NAME at ENDPOINT`.
    #[must_use]
    pub fn describe(&self) -> String {
        format!("project {} at {}", self.place.name, self.endpoint.shown())
    }

    /// The variables that make a `super-code` started by this one record
    /// into the same database as the same project.
    #[must_use]
    pub fn child_environment(&self) -> [(&'static str, String); 2] {
        [
            (place::URL_VARIABLE, self.place.url.clone()),
            (
                place::PROJECT_VARIABLE,
                self.place.folder.display().to_string(),
            ),
        ]
    }

    /// The schema the tables are in.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn schema(&self) -> Result<String, Error> {
        self.call(|client| client.query_one("SELECT current_schema()", &[])?.try_get(0))
    }

    fn project(&self) -> &String {
        &self.place.id
    }

    /// Runs `operation` on the connection. A connection that is lost is made
    /// again for a few seconds, and the operation tried again on it; after
    /// that the store is unreachable.
    fn call<T>(
        &self,
        operation: impl Fn(&mut Client) -> Result<T, postgres::Error>,
    ) -> Result<T, Error> {
        let mut client = self.client.lock().unwrap_or_else(PoisonError::into_inner);
        let error = match operation(&mut client) {
            Ok(value) => return Ok(value),
            Err(error) if !endpoint::is_lost(&error, &client) => return Err(self.failure(error)),
            Err(error) => error,
        };
        let mut cause = endpoint::cause_of(&error);
        let deadline = Instant::now() + RECONNECT_FOR;
        while Instant::now() < deadline {
            thread::sleep(RECONNECT_PAUSE);
            match self.endpoint.connect() {
                Err(lost) => cause = lost.cause,
                Ok(fresh) => {
                    *client = fresh;
                    match operation(&mut client) {
                        Ok(value) => return Ok(value),
                        Err(error) if endpoint::is_lost(&error, &client) => {
                            cause = endpoint::cause_of(&error);
                        }
                        Err(error) => return Err(self.failure(error)),
                    }
                }
            }
        }
        Err(Error::StoreUnreachable {
            endpoint: self.endpoint.shown().to_owned(),
            cause,
        })
    }

    fn failure(&self, source: postgres::Error) -> Error {
        Error::Store {
            endpoint: self.endpoint.shown().to_owned(),
            cause: endpoint::cause_of(&source),
        }
    }

    fn execute(&self, sql: &str, values: &[Param<'_>]) -> Result<u64, Error> {
        self.call(|client| client.execute(sql, values))
    }

    fn rows<T>(
        &self,
        sql: &str,
        values: &[Param<'_>],
        of: fn(&postgres::Row) -> Result<T, postgres::Error>,
    ) -> Result<Vec<T>, Error> {
        self.call(|client| client.query(sql, values)?.iter().map(of).collect())
    }

    fn optional<T>(
        &self,
        sql: &str,
        values: &[Param<'_>],
        of: fn(&postgres::Row) -> Result<T, postgres::Error>,
    ) -> Result<Option<T>, Error> {
        self.call(|client| client.query_opt(sql, values)?.as_ref().map(of).transpose())
    }

    /// Records a run that is about to start and returns its number, the
    /// next of the project.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn start_run(&self, run: &NewRun<'_>) -> Result<i64, Error> {
        let command = Value::from(run.command);
        let skills = Value::from(run.skills);
        let pid = i64::from(std::process::id());
        let sql = "WITH next AS (UPDATE project SET last_run = last_run + 1 WHERE id = $1 \
                   RETURNING last_run) \
                   INSERT INTO run (project, id, purpose, label, config, config_file, \
                   overridden, skills, skills_version, vendor, model, effort, inexact, prompt, \
                   cwd, command, resumed_from, recorder_pid, parent, job, packet, step, status) \
                   SELECT $1, last_run, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, \
                   $15, $16, $17, $18, $19, $20, $21, 'running' FROM next RETURNING id";
        let values: [Param<'_>; 21] = [
            self.project(),
            &run.purpose,
            &run.label,
            &run.config,
            &run.config_file,
            &run.overridden,
            &skills,
            &run.skills_version,
            &run.vendor,
            &run.model,
            &run.effort,
            &run.inexact,
            &run.prompt,
            &run.cwd,
            &command,
            &run.resumed_from,
            &pid,
            &run.parent,
            &run.job,
            &run.packet,
            &run.step,
        ];
        self.call(|client| client.query_one(sql, &values)?.try_get(0))
    }

    /// Appends one normalised event, already encoded as a JSON line.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn add_event(&self, run: i64, body: &str) -> Result<(), Error> {
        let sql = "INSERT INTO event (project, run_id, seq, body) VALUES ($1, $2, \
                   (SELECT COALESCE(MAX(seq), 0) + 1 FROM event WHERE project = $1 \
                   AND run_id = $2), $3::text::json)";
        self.execute(sql, &[self.project(), &run, &body])
            .map(|_| ())
    }

    /// Appends one line exactly as the vendor wrote it.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn add_raw_line(&self, run: i64, stream: Stream, line: &str) -> Result<(), Error> {
        let sql = "INSERT INTO raw_line (project, run_id, seq, stream, line) VALUES ($1, $2, \
                   (SELECT COALESCE(MAX(seq), 0) + 1 FROM raw_line WHERE project = $1 \
                   AND run_id = $2), $3, $4)";
        self.execute(sql, &[self.project(), &run, &stream.as_str(), &line])
            .map(|_| ())
    }

    /// Saves the session id and model as soon as the vendor tells them, so a
    /// run that is killed later can still be resumed.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn note_session(&self, run: i64, outcome: &Outcome) -> Result<(), Error> {
        let sql = "UPDATE run SET session_id = $3, model_reported = $4 \
                   WHERE project = $1 AND id = $2";
        let values: [Param<'_>; 4] = [self.project(), &run, &outcome.session_id, &outcome.model];
        self.execute(sql, &values).map(|_| ())
    }

    /// Closes a run's row with how it ended.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn finish_run(
        &self,
        run: i64,
        status: Status,
        exit_code: Option<i32>,
        duration: Duration,
        outcome: &Outcome,
    ) -> Result<(), Error> {
        let usage = &outcome.usage;
        let duration_ms = i64::try_from(duration.as_millis()).unwrap_or(i64::MAX);
        // The vendor's own total, when it gave one, replaces the counts summed
        // while the run went; when it gave none, those counts stay as they are.
        let has_total = usage.has_any();
        let counted = |column: &str, slot: usize| {
            format!("{column} = CASE WHEN $15 THEN ${slot} ELSE {column} END")
        };
        let sql = format!(
            "UPDATE run SET ended_at = now(), status = $3, exit_code = $4, duration_ms = $5, \
             session_id = $6, model_reported = $7, final_message = $8, cost_usd = $9, \
             {}, {}, {}, {}, {}, tokens_from = CASE WHEN $15 THEN 'end' ELSE tokens_from END \
             WHERE project = $1 AND id = $2",
            counted("tokens_input", 10),
            counted("tokens_output", 11),
            counted("tokens_cache_read", 12),
            counted("tokens_cache_write", 13),
            counted("tokens_reasoning", 14),
        );
        let values: [Param<'_>; 15] = [
            self.project(),
            &run,
            &status.as_str(),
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
            &has_total,
        ];
        self.execute(&sql, &values).map(|_| ())
    }
}
