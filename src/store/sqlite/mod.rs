//! Provides local SQLite recording, to support offline operation so that each job keeps its
//! runs and events across restarts.

mod clean;
mod halt;
mod live;
mod messages;
mod packets;
mod read;

use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use rusqlite::{Connection, params};

use crate::config::ensure_folder;
use crate::error::Error;
use crate::vendors::event::{Outcome, Status, Stream};

use super::records::{NewRun, stored_count};

const SCHEMA: &str = include_str!("schema.sql");
const VIEWS: &str = include_str!("views.sql");

pub const DATABASE_FILE: &str = "runs.db";
/// Raised with each change of `schema.sql` that an existing store does not have.
const SCHEMA_VERSION: i64 = 17;
/// The oldest store that can still be brought up to date.
const OLDEST_UPGRADABLE: i64 = 2;
/// What a store of each version lacks that `CREATE TABLE IF NOT EXISTS` cannot
/// add: the new columns of old tables. New tables come from `schema.sql` itself.
const UPGRADES: &[(i64, &str)] = &[
    (
        3,
        "ALTER TABLE run ADD COLUMN parent INTEGER; ALTER TABLE run ADD COLUMN job TEXT; \
         ALTER TABLE run ADD COLUMN packet TEXT;",
    ),
    (
        6,
        "ALTER TABLE run ADD COLUMN tokens_from TEXT; \
         ALTER TABLE run ADD COLUMN skills_read TEXT;",
    ),
    (8, "ALTER TABLE run ADD COLUMN step TEXT;"),
];
/// Columns of tables that an older store may have made without them, as
/// (table, column, type): added after `schema.sql`, where they are missing.
const ADDED: &[(&str, &str, &str)] = &[
    ("job", "policy_hash", "TEXT"),
    ("job", "table_hash", "TEXT"),
    ("job", "apply_mode", "TEXT"),
    ("job", "lead", "TEXT"),
    ("run", "skills_from", "TEXT"),
    ("run", "role", "TEXT"),
    ("run", "why", "TEXT"),
    ("run", "interruption", "TEXT"),
    ("run", "vendor_pid", "INTEGER"),
    ("run", "native_session_ids", "TEXT NOT NULL DEFAULT '[]'"),
    ("check_record", "after_run", "INTEGER"),
    ("step_up", "rung", "INTEGER"),
    ("clean_step", "added", "INTEGER"),
    ("clean_step", "removed", "INTEGER"),
];
/// The views, dropped before the tables change under them and made again after.
const VIEW_NAMES: &[&str] = &["packet_outcome"];
/// A packet of an older store marked a step-up only as told; it becomes a row.
const STEP_UPS_TOLD: &str = "INSERT INTO step_up (job, packet, told_at) \
    SELECT job, id, strftime('%Y-%m-%dT%H:%M:%fZ', 'now') FROM packet WHERE step_up_told = 1;";
/// A run of an older store named its packet by folder; it names it by id.
const PACKET_KEYS: &str = "UPDATE run SET \
    packet = (SELECT p.id FROM packet p WHERE p.dir = run.packet), \
    job = (SELECT p.job FROM packet p WHERE p.dir = run.packet) WHERE packet LIKE '%/%';";
/// Columns that nothing reads any more, as (table, column): a store that
/// still has one loses it.
const DROPPED: &[(&str, &str)] = &[
    ("clean_step", "commit_hash"),
    ("job", "confirmed_at"),
    ("packet", "step_up_told"),
];
const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ', 'now')";

/// How long a command waits for another command's write to the store.
const BUSY_LIMIT: Duration = Duration::from_secs(10);

fn is_busy(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    )
}

pub(super) struct Sqlite {
    connection: Connection,
    path: PathBuf,
}

impl Sqlite {
    /// Opens the store in `folder`, creating the folder, its `.gitignore` and
    /// the tables when they are missing.
    ///
    /// # Errors
    /// [`Error::Io`] if the folder cannot be made, [`Error::Store`] if SQLite fails.
    pub(super) fn open(folder: &Path) -> Result<Sqlite, Error> {
        // The store holds prompts and transcripts, so Git must never pick it up.
        ensure_folder(folder).map_err(|source| Error::Io {
            path: folder.to_path_buf(),
            source,
        })?;
        // A real path, so that the store named to a child in another folder
        // is this same store.
        let folder = fs::canonicalize(folder).map_err(|source| Error::Io {
            path: folder.to_path_buf(),
            source,
        })?;
        let path = folder.join(DATABASE_FILE);
        let store = Connection::open(&path).map(|connection| Sqlite {
            connection,
            path: path.clone(),
        });
        let store = store.map_err(|source| Error::Store { path, source })?;
        // Switching a new file to WAL takes a lock that SQLite does not wait
        // for, so two commands that open a new store at once would have one
        // fail; that one tries again until the other is done.
        let deadline = Instant::now() + BUSY_LIMIT;
        loop {
            match store.prepare() {
                Err(Error::Store { source, .. })
                    if is_busy(&source) && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(20));
                }
                prepared => return prepared.map(|()| store),
            }
        }
    }

    /// Several runs write one store at the same time: WAL lets readers follow
    /// a live run, and the timeout makes a writer wait for another's commit.
    /// Each event is its own commit; `NORMAL` keeps every commit through a
    /// killed process and syncs to disk only at checkpoints, not at each event.
    fn prepare(&self) -> Result<(), Error> {
        let connection = &self.connection;
        let version = connection
            .busy_timeout(BUSY_LIMIT)
            .and_then(|()| connection.pragma_update(None, "journal_mode", "WAL"))
            .and_then(|()| connection.pragma_update(None, "synchronous", "NORMAL"))
            .and_then(|()| connection.query_row("PRAGMA user_version", [], |row| row.get(0)));
        let version: i64 = version.map_err(|source| self.failure(source))?;
        if version == SCHEMA_VERSION {
            return Ok(());
        }
        // Two commands may open a new store at once. The write lock makes one
        // wait until the other has made the tables and set the version, so
        // neither takes a half-made store for an outdated one.
        connection
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|source| self.failure(source))?;
        let made = self.make_tables();
        let ended = connection.execute_batch(if made.is_ok() { "COMMIT" } else { "ROLLBACK" });
        made.and(ended.map_err(|source| self.failure(source)))
    }

    /// Makes the tables of a new store; refuses a store that has tables of
    /// another version. Runs inside the transaction of `prepare`.
    fn make_tables(&self) -> Result<(), Error> {
        let connection = &self.connection;
        let state = connection
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .and_then(|version| {
                let mut tables =
                    connection.prepare("SELECT 1 FROM sqlite_master WHERE name = 'run'")?;
                Ok((version, tables.exists([])?))
            });
        match state.map_err(|source| self.failure(source))? {
            (SCHEMA_VERSION, _) => Ok(()),
            (version, true) if !(OLDEST_UPGRADABLE..SCHEMA_VERSION).contains(&version) => {
                Err(Error::StoreOutdated {
                    path: self.path.clone(),
                })
            }
            (version, has_runs) => {
                // A store with runs keeps them: its old tables gain their new
                // columns, then every table it lacks is made.
                let upgrades = VIEW_NAMES
                    .iter()
                    .try_for_each(|view| {
                        connection.execute_batch(&format!("DROP VIEW IF EXISTS {view}"))
                    })
                    .and_then(|()| {
                        UPGRADES
                            .iter()
                            .filter(|(from, _)| has_runs && *from >= version)
                            .try_for_each(|(_, sql)| connection.execute_batch(sql))
                    });
                upgrades
                    .and_then(|()| connection.execute_batch(SCHEMA))
                    .and_then(|()| ADDED.iter().try_for_each(|added| self.add_column(*added)))
                    .and_then(|()| match self.has_column("packet", "step_up_told")? {
                        true => connection.execute_batch(STEP_UPS_TOLD),
                        false => Ok(()),
                    })
                    .and_then(|()| {
                        DROPPED
                            .iter()
                            .try_for_each(|dropped| self.drop_column(*dropped))
                    })
                    .and_then(|()| connection.execute_batch(PACKET_KEYS))
                    .and_then(|()| connection.execute_batch(VIEWS))
                    .and_then(|()| connection.pragma_update(None, "user_version", SCHEMA_VERSION))
                    .map_err(|source| self.failure(source))
            }
        }
    }

    /// Adds `column` to `table` where an older store lacks it.
    fn add_column(&self, (table, column, kind): (&str, &str, &str)) -> rusqlite::Result<()> {
        match self.has_column(table, column)? {
            true => Ok(()),
            false => self
                .connection
                .execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {kind}")),
        }
    }

    fn has_column(&self, table: &str, column: &str) -> rusqlite::Result<bool> {
        self.connection
            .prepare("SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2")?
            .exists(params![table, column])
    }

    /// Drops `column` from `table` where an older store still has it.
    fn drop_column(&self, (table, column): (&str, &str)) -> rusqlite::Result<()> {
        match self.has_column(table, column)? {
            true => self
                .connection
                .execute_batch(&format!("ALTER TABLE {table} DROP COLUMN {column}")),
            false => Ok(()),
        }
    }

    fn failure(&self, source: rusqlite::Error) -> Error {
        Error::Store {
            path: self.path.clone(),
            source,
        }
    }

    #[must_use]
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    /// Records which repository and host the file's project is, made the
    /// first time with an identity of its own, and returns that identity.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(super) fn name_project(&self, id: &str, repo: &str, host: &str) -> Result<String, Error> {
        let named = self
            .connection
            .execute(
                &format!(
                    "INSERT INTO project (id, repo, host, first_seen) SELECT ?1, ?2, ?3, {NOW} \
                     WHERE NOT EXISTS (SELECT 1 FROM project)"
                ),
                params![id, repo, host],
            )
            .and_then(|_| {
                self.connection.execute(
                    "UPDATE project SET repo = ?1, host = ?2 WHERE repo <> ?1 OR host <> ?2",
                    params![repo, host],
                )
            })
            .and_then(|_| {
                self.connection
                    .query_row("SELECT id FROM project", [], |row| row.get(0))
            });
        named.map_err(|source| self.failure(source))
    }

    /// Records a run that is about to start and returns its id.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(super) fn register_run(
        &self,
        run: &NewRun<'_>,
        owner: Option<&super::PacketRecord>,
    ) -> Result<i64, Error> {
        let command = serde_json::Value::from(run.command).to_string();
        let skills = serde_json::Value::from(run.skills).to_string();
        // A fresh context changes the vendor session but continues the
        // assignment. Claim both the ID and the resume chain in this write.
        let tx = self
            .connection
            .unchecked_transaction()
            .map_err(|source| self.failure(source))?;
        let inserted = tx.execute(
            &format!(
                "INSERT INTO run (purpose, label, config, config_file, overridden, skills, \
                 skills_version, vendor, model, effort, inexact, prompt, cwd, command, \
                 resumed_from, recorder_pid, parent, job, packet, step, skills_from, role, why, \
                 started_at, status, session_id) SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, \
                 ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, {NOW}, 'running', ?24 \
                 WHERE (?24 IS NULL OR NOT EXISTS (SELECT 1 FROM run WHERE vendor = ?8 \
                 AND session_id = ?24 AND status = 'running')) \
                 AND (?15 IS NULL OR NOT EXISTS ( \
                   WITH RECURSIVE chain(id, previous, requested) AS ( \
                     SELECT id, resumed_from, id = ?15 FROM run WHERE id = ?15 OR status = 'running' \
                     UNION SELECT r.id, r.resumed_from, c.requested FROM run r JOIN chain c ON r.id = c.previous \
                   ) SELECT 1 FROM chain a JOIN chain b ON a.id = b.id WHERE a.requested AND NOT b.requested))"
            ),
            params![
                run.purpose,
                run.label,
                run.config,
                run.config_file,
                run.overridden.as_ref().map(serde_json::Value::to_string),
                skills,
                run.skills_version,
                run.vendor,
                run.model,
                run.effort,
                run.inexact,
                run.prompt,
                run.cwd,
                command,
                run.resumed_from,
                std::process::id(),
                run.parent,
                run.job,
                run.packet,
                run.step,
                run.skills_from,
                run.role,
                run.why,
                run.session,
            ],
        );
        if inserted.map_err(|source| self.failure(source))? == 0 {
            return Err(super::records::session_busy());
        }
        let id = tx.last_insert_rowid();
        if let Some(packet) = owner {
            let claimed = tx
                .execute(
                    "UPDATE packet SET run_id = ?1, tree = ?2, status = 'running' \
                 WHERE job = ?3 AND id = ?4 AND status = ?5 AND run_id IS ?6 \
                 AND EXISTS (SELECT 1 FROM job WHERE id = ?3 AND status = 'running')",
                    params![
                        id,
                        run.cwd,
                        packet.job,
                        packet.id,
                        packet.status,
                        packet.run_id
                    ],
                )
                .map_err(|source| self.failure(source))?;
            if claimed != 1 {
                return Err(packet.changed());
            }
        }
        tx.commit().map_err(|source| self.failure(source))?;
        Ok(id)
    }

    /// Appends one normalised event, already encoded as a JSON line.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(super) fn add_event(&self, run: i64, body: &str) -> Result<(), Error> {
        let added = self.connection.execute(
            &format!(
                "INSERT INTO event (run_id, seq, at, body) VALUES (?1, \
                 (SELECT COALESCE(MAX(seq), 0) + 1 FROM event WHERE run_id = ?1), {NOW}, ?2)"
            ),
            params![run, body],
        );
        added.map(|_| ()).map_err(|source| self.failure(source))
    }

    /// Appends one line exactly as the vendor wrote it.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(super) fn add_raw_line(&self, run: i64, stream: Stream, line: &str) -> Result<(), Error> {
        let added = self.connection.execute(
            &format!(
                "INSERT INTO raw_line (run_id, seq, at, stream, line) VALUES (?1, \
                 (SELECT COALESCE(MAX(seq), 0) + 1 FROM raw_line WHERE run_id = ?1), {NOW}, \
                 ?2, ?3)"
            ),
            params![run, stream.as_str(), line],
        );
        added.map(|_| ()).map_err(|source| self.failure(source))
    }

    /// Saves the session id and model as soon as the vendor tells them, so a
    /// run that is killed later can still be resumed.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(super) fn note_session(&self, run: i64, outcome: &Outcome) -> Result<(), Error> {
        let noted = self.connection.execute(
            "UPDATE run SET session_id = COALESCE(?2, session_id), model_reported = ?3, \
             native_session_ids = ?4 WHERE id = ?1",
            params![
                run,
                outcome.session_id,
                outcome.model,
                serde_json::json!(outcome.native_session_ids).to_string()
            ],
        );
        noted.map(|_| ()).map_err(|source| self.failure(source))
    }

    /// Closes a run's row with how it ended.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(super) fn finish_run(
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
            format!("{column} = CASE WHEN ?14 THEN ?{slot} ELSE {column} END")
        };
        let finished = self.connection.execute(
            &format!(
                "UPDATE run SET ended_at = {NOW}, status = ?2, exit_code = ?3, \
                 duration_ms = ?4, session_id = COALESCE(?5, session_id), model_reported = ?6, final_message = ?7, \
                 cost_usd = ?8, interruption = ?15, native_session_ids = ?16, {}, {}, {}, {}, {}, \
                 tokens_from = CASE WHEN ?14 THEN 'end' ELSE tokens_from END WHERE id = ?1",
                counted("tokens_input", 9),
                counted("tokens_output", 10),
                counted("tokens_cache_read", 11),
                counted("tokens_cache_write", 12),
                counted("tokens_reasoning", 13),
            ),
            params![
                run,
                status.as_str(),
                exit_code,
                duration_ms,
                outcome.session_id,
                outcome.model,
                outcome.final_message,
                outcome.cost_usd,
                stored_count(usage.input_tokens),
                stored_count(usage.output_tokens),
                stored_count(usage.cache_read_tokens),
                stored_count(usage.cache_write_tokens),
                stored_count(usage.reasoning_tokens),
                has_total,
                outcome.interruption.map(|reason| reason.as_str()),
                serde_json::json!(outcome.native_session_ids).to_string(),
            ],
        );
        finished.map(|_| ()).map_err(|source| self.failure(source))
    }
}
