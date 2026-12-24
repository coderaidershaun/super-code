//! Provides PostgreSQL recording, to support a central database so that each project's runs and
//! agents retain their own identifiers.

mod clean;
mod confirmation;
mod endpoint;
mod halt;
mod live;
mod master;
mod messages;
mod migrate;
mod packets;
mod read;
mod transaction;
mod transcript;

use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use postgres::Client;
use postgres::types::ToSql;
use serde_json::Value;

use super::records::NewRun;
use crate::error::Error;

pub use endpoint::Endpoint;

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

/// One parameter of a statement.
type Param<'a> = &'a (dyn ToSql + Sync);

fn current_schema(client: &mut Client) -> Result<String, postgres::Error> {
    client.query_one("SELECT current_schema()", &[])?.try_get(0)
}

/// One project's records in one database, over one connection that the
/// process holds until it ends.
pub(super) struct Postgres {
    client: Mutex<Client>,
    endpoint: Endpoint,
    project: String,
    schema: String,
    transcript: transcript::Transcript,
}

impl Postgres {
    /// Connects to the database `url` names, brings its tables up to date,
    /// and records as the project `project`.
    ///
    /// # Errors
    /// [`Error::DatabaseUrl`] for a URL that cannot be read,
    /// [`Error::StoreUnreachable`] when the server cannot be reached, and
    /// [`Error::StoreSetup`] or [`Error::Store`] when the tables cannot be made.
    pub(super) fn open(url: &str, project: &str) -> Result<Postgres, Error> {
        let endpoint = Endpoint::parse(url).map_err(|reason| Error::DatabaseUrl { reason })?;
        let mut client = endpoint.connect().map_err(|lost| Error::StoreUnreachable {
            endpoint: endpoint.shown().to_owned(),
            cause: lost.cause,
        })?;
        migrate::migrate(&mut client, endpoint.shown())?;
        let schema = current_schema(&mut client).map_err(|source| Error::Database {
            endpoint: endpoint.shown().to_owned(),
            cause: endpoint::cause_of(&source),
        })?;
        Ok(Postgres {
            client: Mutex::new(client),
            endpoint,
            project: project.to_owned(),
            schema,
            transcript: transcript::Transcript::default(),
        })
    }

    /// The database as a person reads it, with no password.
    #[must_use]
    pub(super) fn endpoint(&self) -> &str {
        self.endpoint.shown()
    }

    /// Records the repository and host of the project, refreshed when they
    /// changed, and returns its identity.
    ///
    /// # Errors
    /// The errors of the store.
    pub(super) fn name_project(&self, id: &str, repo: &str, host: &str) -> Result<String, Error> {
        self.execute(
            "INSERT INTO project (id, repo, host) VALUES ($1, $2, $3) \
             ON CONFLICT (id) DO UPDATE SET repo = EXCLUDED.repo, host = EXCLUDED.host \
             WHERE project.repo <> EXCLUDED.repo OR project.host <> EXCLUDED.host",
            &[&id, &repo, &host],
        )?;
        Ok(id.to_owned())
    }

    /// Recovery needs the original schema even when the server is offline.
    pub(super) fn schema(&self) -> &str {
        &self.schema
    }

    fn project(&self) -> &String {
        &self.project
    }

    /// Serialize registration with master stops before taking a job lock.
    /// Job and check inserts can already own that job or master row and
    /// still need KEY SHARE on the project for their foreign keys.
    fn lock_admission(&self, tx: &mut postgres::Transaction<'_>) -> Result<(), postgres::Error> {
        tx.query_one(
            "SELECT id FROM project WHERE id = $1 FOR NO KEY UPDATE",
            &[self.project()],
        )?;
        Ok(())
    }

    /// Reconnect and replay after a lost response. A write must be safe to
    /// repeat, use a stable key, or go through `write_once`.
    fn call<T>(
        &self,
        mut operation: impl FnMut(&mut Client) -> Result<T, postgres::Error>,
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
                Ok(mut fresh) => {
                    match current_schema(&mut fresh) {
                        Ok(schema) if schema == self.schema => {}
                        Ok(_) => {
                            cause = "the database schema changed while reconnecting".to_owned();
                            break;
                        }
                        Err(error) => {
                            cause = endpoint::cause_of(&error);
                            continue;
                        }
                    }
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
        // A live connection can still lose the ability to record a turn.
        // These causes reach the local loss note. Never include SQL text or
        // server-supplied diagnostics, which can quote the rejected data.
        let cause = match source.code().map(postgres::error::SqlState::code) {
            Some("42501") => "no permission to record work",
            Some("25006") => "the database is read-only",
            Some("58030") => "database I/O failed",
            Some("57014") => "a database statement timed out or was canceled",
            Some("53100") => "the database disk is full",
            Some("53200" | "53300" | "53400") => "the database ran out of resources",
            Some("55P03") => "a database lock was unavailable",
            Some("40001" | "40P01") => "a concurrent transaction prevented recording",
            _ => {
                return Error::Database {
                    endpoint: self.endpoint.shown().to_owned(),
                    cause: endpoint::cause_of(&source),
                };
            }
        };
        Error::StoreUnreachable {
            endpoint: self.endpoint.shown().to_owned(),
            cause: cause.to_owned(),
        }
    }

    pub(super) fn request_pause(&self, run: i64, reason: &str) -> Result<bool, Error> {
        let sql =
            "UPDATE run SET interruption = $3 WHERE project = $1 AND id = $2 AND status = 'running'
                   AND (interruption IS NULL OR interruption = $3)";
        self.change(sql, &[self.project(), &run, &reason])
            .map(|rows| rows == 1)
    }

    pub(super) fn requested_pause(&self, run: i64) -> Result<Option<String>, Error> {
        let sql = "SELECT (SELECT interruption FROM run WHERE project = $1 AND id = $2)";
        self.call(|client| client.query_one(sql, &[self.project(), &run])?.try_get(0))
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
    pub(super) fn register_run(
        &self,
        run: &NewRun<'_>,
        owner: Option<&super::PacketRecord>,
        generation: Option<i64>,
    ) -> Result<i64, Error> {
        let command = Value::from(run.command);
        let skills = Value::from(run.skills);
        let pid = i64::from(std::process::id());
        // Keep this identity across reconnects. A dropped COMMIT response
        // must not allocate a second run or claim the same packet twice.
        let key = super::place::new_identity(run.cwd.as_ref())?;
        let sql = "WITH next AS (UPDATE project SET last_run = last_run + 1 WHERE id = $1 \
                   RETURNING last_run) \
                   INSERT INTO run (project, id, purpose, label, config, config_file, \
                   overridden, skills, skills_version, vendor, model, effort, inexact, prompt, \
                   cwd, command, resumed_from, recorder_pid, parent, job, packet, step, \
                   skills_from, role, why, status, session_id, registration_key, boot_id) \
                   SELECT $1, last_run, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, \
                   $15, $16, $17, $18, $19, $20, $21, $22, $23, $24, 'running', $25, $26, $27 FROM next \
                   RETURNING id";
        let values: [Param<'_>; 27] = [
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
            &run.skills_from,
            &run.role,
            &run.why,
            &run.session,
            &key,
            &super::repo::boot(),
        ];
        self.call(|client| {
            let mut tx = client.transaction()?;
            self.lock_admission(&mut tx)?;
            if let Some(row) = tx.query_opt(
                "SELECT id FROM run WHERE project = $1 AND registration_key = $2",
                &[self.project(), &key],
            )? {
                return row.try_get(0).map(Ok);
            }
            let exclusive = run.step == Some(NewRun::HELPER_WRITE);
            if exclusive || run.step.is_none() {
                for row in tx.query(
                    "SELECT id, cwd FROM run WHERE project = $1 AND status = 'running' \
                     AND (step = $2 OR ($3 AND step IS NULL))",
                    &[self.project(), &NewRun::HELPER_WRITE, &exclusive],
                )? {
                    if let Err(busy) = run.check_writer(row.try_get(0)?, row.try_get(1)?) {
                        return Ok(Err(busy));
                    }
                }
            }
            if run.step == Some(NewRun::HELPER)
                && let Some(parent) = run.parent
                && tx.query_opt(
                    "SELECT id FROM run WHERE project = $1 AND id = $2 AND status = 'running' AND job = $3 AND config = $4 FOR SHARE",
                    &[self.project(), &parent, &run.job, &run.config],
                )?.is_none()
            {
                return Ok(Err(super::recovery::ended_lead(parent)));
            }
            if let Some(parent) = run.parent
                && let Some(row) = tx.query_opt(
                    "SELECT interruption FROM run WHERE project = $1 AND id = $2 FOR SHARE",
                    &[self.project(), &parent],
                )?
                && row.try_get::<_, Option<String>>(0)?.is_some()
            {
                return Ok(Err(super::stop::pausing(parent)));
            }
            if let Some(job) = run.job
                && let Some(row) = tx.query_opt(
                    "SELECT j.status, COALESCE(m.stopped, false), m.generation FROM job j \
                     LEFT JOIN master_job a ON a.project = j.project AND a.job = j.id \
                     LEFT JOIN master m ON m.project = a.project AND m.id = a.master \
                     WHERE j.project = $1 AND j.id = $2 FOR SHARE OF j",
                    &[self.project(), &job],
                )?
            {
                // A packet-only block leaves the job unchanged. Read the packet
                // after taking the job lock, in case we waited for that block.
                let packet_status: Option<String> = if let Some(packet) = run.packet {
                    tx.query_opt(
                        "SELECT status FROM packet WHERE project = $1 AND job = $2 AND id = $3 FOR SHARE",
                        &[self.project(), &job, &packet],
                    )?.map(|row| row.try_get(0)).transpose()?
                } else {
                    None
                };
                if let Some(reason) = super::RunStop::from_status(row.try_get(0)?, packet_status.as_deref(), row.try_get(1)?, None) {
                    return Ok(Err(reason.refusal(job)));
                }
                if generation.is_some() && generation != row.try_get::<_, Option<i64>>(2)? {
                    return Ok(Err(super::RunStop::OldLaunch.refusal(job)));
                }
                if let Err(full) = self.check_limit(&mut tx, job)? {
                    return Ok(Err(full));
                }
            }
            if run.session.is_some() || run.resumed_from.is_some() {
                // A fresh context changes the vendor session but continues
                // the same assignment. Refuse a shared ancestor as well.
                let busy: bool = tx.query_one(
                    "WITH RECURSIVE chain(id, previous, requested) AS ( \
                       SELECT id, resumed_from, id = $4 FROM run WHERE project = $1 \
                       AND (id = $4 OR status = 'running') \
                       UNION SELECT r.id, r.resumed_from, c.requested FROM run r JOIN chain c \
                       ON r.id = c.previous WHERE r.project = $1 \
                     ) SELECT EXISTS (SELECT 1 FROM run WHERE project = $1 AND vendor = $2 \
                     AND session_id = $3 AND status = 'running') OR EXISTS (SELECT 1 \
                     FROM chain a JOIN chain b ON a.id = b.id WHERE a.requested AND NOT b.requested)",
                    &[self.project(), &run.vendor, &run.session, &run.resumed_from],
                )?.try_get(0)?;
                if busy {
                    return Ok(Err(super::records::session_busy()));
                }
            }
            if let Some(previous) = run.resumed_from
                && let Some(row) = tx.query_opt(
                    "SELECT id FROM run WHERE project = $1 AND resumed_from = $2 ORDER BY id LIMIT 1",
                    &[self.project(), &previous],
                )?
            {
                return Ok(Err(super::recovery::already_continued(previous, row.try_get(0)?)));
            }
            let id: i64 = tx.query_one(sql, &values)?.try_get(0)?;
            if let Some(packet) = owner {
                let claimed = tx.execute(
                    "UPDATE packet SET run_id = $2, tree = $3, status = 'running' \
                     WHERE project = $1 AND job = $4 AND id = $5 AND status = $6 \
                     AND run_id IS NOT DISTINCT FROM $7 \
                     AND EXISTS (SELECT 1 FROM job WHERE project = $1 AND id = $4 AND status = 'running')",
                    &[self.project(), &id, &run.cwd, &packet.job, &packet.id, &packet.status, &packet.run_id],
                )?;
                if claimed != 1 {
                    return Ok(Err(packet.changed()));
                }
            }
            tx.commit()?;
            Ok(Ok(id))
        })?
    }
}
