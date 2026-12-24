//! Provides ordered database migrations, to support concurrent startup so that each change is
//! applied and recorded once.

use postgres::Client;

use super::endpoint::cause_of;
use crate::error::Error;

/// Each change in order; the version of a store is how many it has. A new
/// change is added at the end and never edits one before it.
const MIGRATIONS: &[&str] = &[
    include_str!("schema.sql"),
    // Two columns that were written and never read.
    "ALTER TABLE clean_step DROP COLUMN commit_hash; ALTER TABLE job DROP COLUMN confirmed_at;",
    include_str!("decisions.sql"),
    include_str!("facts.sql"),
    // The rung of the policy's ladder each step-up named.
    "ALTER TABLE step_up ADD COLUMN rung bigint;",
    include_str!("messages.sql"),
    // Delivery cannot switch from a question to auto-apply mid-build.
    "ALTER TABLE job ADD COLUMN apply_mode text;",
    "ALTER TABLE run ADD COLUMN interruption text, ADD COLUMN vendor_pid bigint; \
     CREATE OR REPLACE VIEW runs AS SELECT project.repo, project.host, run.* \
     FROM run JOIN project ON project.id = run.project;",
    "ALTER TABLE run ADD COLUMN native_session_ids jsonb NOT NULL DEFAULT '[]'::jsonb; \
     CREATE OR REPLACE VIEW runs AS SELECT project.repo, project.host, run.* \
     FROM run JOIN project ON project.id = run.project;",
    "ALTER TABLE job ADD COLUMN lead jsonb;",
    include_str!("replies.sql"),
    include_str!("master.sql"),
    // A stop invalidates pending launches and targets workers by run ID.
    "ALTER TABLE master ADD COLUMN generation bigint NOT NULL DEFAULT 0; \
     ALTER TABLE run ADD COLUMN stop_requested boolean NOT NULL DEFAULT false; \
     CREATE OR REPLACE VIEW runs AS SELECT project.repo, project.host, run.* \
     FROM run JOIN project ON project.id = run.project;",
    // A recorder can lose the acknowledgement after its registration commits.
    "ALTER TABLE run ADD COLUMN registration_key text, ADD UNIQUE (project, registration_key);",
    // An interrupted job claim must not retire the folder it just reserved.
    "ALTER TABLE job ADD COLUMN creation_key text;",
    "ALTER TABLE run ADD COLUMN boot_id text;",
    "ALTER TABLE master ADD COLUMN limit_approved_at text, \
     ADD COLUMN job_limit bigint NOT NULL DEFAULT 3 \
     CHECK (job_limit > 0 AND (job_limit <= 3 OR limit_approved_at IS NOT NULL)); \
     CREATE INDEX active_job ON run (project, job) WHERE status = 'running'; \
     CREATE INDEX continued_run ON run (project, resumed_from) WHERE resumed_from IS NOT NULL;",
];

/// Any number that no other program takes the lock of: the store's changes
/// are made by one process at a time.
const LOCK: i64 = 0x5375_7065_7243_6f64;

/// Brings the tables up to date: the changes a store lacks, in one
/// transaction, under a lock, so two processes that start at once do not
/// both make them.
///
/// # Errors
/// [`Error::StoreSetup`] for a store of a newer version or a schema that
/// cannot hold the tables, [`Error::StoreUnreachable`] on a lost connection.
pub(super) fn migrate(client: &mut Client, endpoint: &str) -> Result<(), Error> {
    let setup = |problem: String| Error::StoreSetup {
        endpoint: endpoint.to_owned(),
        problem,
    };
    let latest = i32::try_from(MIGRATIONS.len()).unwrap_or(i32::MAX);
    if applied(client).map_err(|error| failed(endpoint, &error))? == latest {
        return Ok(());
    }
    let made = (|| -> Result<Result<(), String>, postgres::Error> {
        let mut transaction = client.transaction()?;
        transaction.query_one("SELECT pg_advisory_xact_lock($1)", &[&LOCK])?;
        if let Some(problem) = make_schema(&mut transaction)? {
            return Ok(Err(problem));
        }
        transaction.batch_execute(
            "CREATE TABLE IF NOT EXISTS super_code_migration (\
             version integer PRIMARY KEY, applied_at timestamptz NOT NULL DEFAULT now())",
        )?;
        let version: i32 = transaction
            .query_one(
                "SELECT COALESCE(MAX(version), 0) FROM super_code_migration",
                &[],
            )?
            .try_get(0)?;
        if version > latest {
            return Ok(Err(format!(
                "its tables are at version {version}, newer than this super-code knows \
                 ({latest}); update super-code"
            )));
        }
        for (at, change) in MIGRATIONS
            .iter()
            .enumerate()
            .skip(version.unsigned_abs() as usize)
        {
            transaction.batch_execute(change)?;
            let number = i32::try_from(at + 1).unwrap_or(i32::MAX);
            transaction.execute(
                "INSERT INTO super_code_migration (version) VALUES ($1)",
                &[&number],
            )?;
        }
        transaction.commit()?;
        Ok(Ok(()))
    })();
    match made {
        Ok(result) => result.map_err(setup),
        Err(error) => Err(match error.code().map(postgres::error::SqlState::code) {
            Some("42P07") => setup(format!(
                "{}; super-code needs a database or schema of its own, such as \
                 ?options=-csearch_path%3Dsuper_code on the URL",
                cause_of(&error)
            )),
            Some("42501") => setup(format!(
                "{}; the user needs the right to create tables (and the schema, when \
                 it is missing)",
                cause_of(&error)
            )),
            _ => failed(endpoint, &error),
        }),
    }
}

/// The version of the store, 0 for a database without one.
fn applied(client: &mut Client) -> Result<i32, postgres::Error> {
    let exists: bool = client
        .query_one(
            "SELECT to_regclass('super_code_migration') IS NOT NULL",
            &[],
        )?
        .try_get(0)?;
    if !exists {
        return Ok(0);
    }
    client
        .query_one(
            "SELECT COALESCE(MAX(version), 0) FROM super_code_migration",
            &[],
        )?
        .try_get(0)
}

/// Makes the schema the connection writes to when it does not exist yet: the
/// first of its `search_path`, as `options=-csearch_path=NAME` sets it.
fn make_schema(
    transaction: &mut postgres::Transaction<'_>,
) -> Result<Option<String>, postgres::Error> {
    let current: Option<String> = transaction
        .query_one("SELECT current_schema()", &[])?
        .try_get(0)?;
    if current.is_some() {
        return Ok(None);
    }
    let path: String = transaction
        .query_one("SELECT current_setting('search_path')", &[])?
        .try_get(0)?;
    let first = path.split(',').next().unwrap_or("").trim();
    let name = first.trim_matches('"').replace("\"\"", "\"");
    if name.is_empty() || name == "$user" {
        return Ok(Some(format!(
            "no schema of the search_path ({path}) exists; name one with \
             ?options=-csearch_path%3Dsuper_code"
        )));
    }
    let quoted = format!("\"{}\"", name.replace('"', "\"\""));
    transaction.batch_execute(&format!("CREATE SCHEMA IF NOT EXISTS {quoted}"))?;
    Ok(None)
}

fn failed(endpoint: &str, error: &postgres::Error) -> Error {
    let endpoint = endpoint.to_owned();
    let cause = cause_of(error);
    if error.as_db_error().is_some() && !error.is_closed() {
        return Error::Database { endpoint, cause };
    }
    Error::StoreUnreachable { endpoint, cause }
}
