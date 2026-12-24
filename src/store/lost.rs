//! Provides a local record of a disconnected run, to support reconnection
//! so that a second outage cannot hide the stop or affect another database.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::ErrorCode;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::rows::Row;
pub(super) use super::transcript::RESULT_COLUMNS;
use super::transcript::Terminal;
use super::{Backend, Store};
use crate::error::Error;
use crate::vendors::Interruption;
use crate::vendors::event::{Event, Outcome, Status, Usage, valid_session_id};

/// Older installations wrote one unscoped file for PostgreSQL.
const NOTE_FILE: &str = "store-lost";
pub(super) const STORE_LOST: &str = "store-lost";

#[derive(Serialize, Deserialize)]
pub(super) struct Loss {
    pub(super) run: i64,
    pub(super) seconds: f64,
    pub(super) cause: String,
    pub(super) session: Option<String>,
    #[serde(default)]
    usage: Usage,
    tokens_from: Option<String>,
    cost_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unconfirmed_vendor: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    boot: Option<String>,
}

impl Loss {
    pub(super) fn spend(&self) -> (Usage, Option<&str>, Option<f64>) {
        (
            self.usage.clone(),
            self.tokens_from.as_deref(),
            self.cost_usd,
        )
    }

    pub(super) fn event(&self) -> String {
        let message = format!(
            "super-code stopped the agent: the database could not be reached ({}), \
             so nothing more of this run could be recorded",
            self.cause
        );
        serde_json::json!(Event::Error { message }).to_string()
    }

    /// Earlier versions wrote tab-separated records without a session ID.
    fn parse(line: &str) -> Option<Self> {
        if line.starts_with('{') {
            return serde_json::from_str(line).ok();
        }
        let mut parts = line.splitn(3, '\t');
        Some(Self {
            run: parts.next()?.parse().ok()?,
            seconds: parts.next()?.parse().ok()?,
            cause: parts.next()?.to_owned(),
            session: None,
            usage: Usage::default(),
            tokens_from: None,
            cost_usd: None,
            unconfirmed_vendor: None,
            boot: None,
        })
    }
}

impl Store {
    /// A caller can place SQLite outside its project. Every reader of that
    /// database must see the same pending stops.
    fn notes_folder(&self) -> &Path {
        match &self.backend {
            Backend::Postgres(_) => self.folder(),
            Backend::Sqlite(db) => db.path().parent().unwrap_or(self.folder()),
        }
    }

    /// A server can hold the same project and run numbers in several
    /// schemas. The displayed endpoint omits connection options and secrets.
    fn note_path(&self, schema: Option<&str>) -> PathBuf {
        let mut scope = format!("{}\0{}", self.shown(), self.project.id);
        if let Some(name) = schema {
            scope.push('\0');
            scope.push_str(name);
        }
        let key = Sha256::digest(scope.as_bytes());
        self.notes_folder().join(format!("{NOTE_FILE}-{key:x}"))
    }

    fn loss_path(&self) -> PathBuf {
        match &self.backend {
            Backend::Postgres(db) => self.note_path(Some(db.schema())),
            Backend::Sqlite(_) => self.note_path(None),
        }
    }

    fn lock_notes(&self) -> io::Result<File> {
        // A custom SQLite store can be inside a checkout whose directory
        // the caller already locked. Never acquire that lock a second time.
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.notes_folder().join(".store-loss.lock"))?;
        lock.lock()?;
        Ok(lock)
    }

    /// A killed writer must not leave a truncated line that prevents all
    /// earlier stops from replaying. Session IDs belong in a private file.
    fn append_loss(&self, loss: &Loss) -> io::Result<()> {
        let _lock = self.lock_notes()?;
        let path = self.loss_path();
        let temp = path.with_extension(format!("{}-{}.tmp", std::process::id(), loss.run));
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&temp)?;
        let mut write = || -> io::Result<()> {
            match File::open(&path) {
                Ok(mut previous) => {
                    io::copy(&mut previous, &mut file)?;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            serde_json::to_writer(&mut file, loss)?;
            file.write_all(b"\n")?;
            file.sync_all()?;
            fs::rename(&temp, &path)
        };
        write().inspect_err(|_| {
            let _ = fs::remove_file(&temp);
        })
    }

    /// Record a lost connection locally until the stop reaches the database.
    pub fn note_lost_run(&self, run: i64, error: &Error) {
        self.note_loss_with_outcome(run, error, &Outcome::default(), None);
    }

    /// Save only the session and spend reported through the last flushed
    /// line. A disconnected recorder must never spool the answer or tools.
    pub(crate) fn note_loss_with_outcome(
        &self,
        run: i64,
        error: &Error,
        outcome: &Outcome,
        unconfirmed_vendor: Option<u32>,
    ) {
        let cause = match (&self.backend, error) {
            (Backend::Postgres(_), Error::StoreUnreachable { endpoint, cause })
                if endpoint == self.shown() =>
            {
                cause.replace(['\t', '\n', '\r'], " ")
            }
            (Backend::Sqlite(db), Error::Store { path, source }) if path == db.path() => {
                let Some(error) = source.sqlite_error() else {
                    return;
                };
                match error.code {
                    ErrorCode::PermissionDenied
                    | ErrorCode::AuthorizationForStatementDenied
                    | ErrorCode::DatabaseBusy
                    | ErrorCode::DatabaseLocked
                    | ErrorCode::ReadOnly
                    | ErrorCode::SystemIoFailure
                    | ErrorCode::DiskFull
                    | ErrorCode::CannotOpen => error.to_string(),
                    _ => return,
                }
            }
            _ => return,
        };
        let (usage, source) = outcome.counts();
        let loss = Loss {
            run,
            seconds: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs_f64(),
            cause,
            session: outcome
                .session_id
                .as_deref()
                .filter(|id| valid_session_id(id))
                .map(str::to_owned),
            usage,
            tokens_from: source.map(str::to_owned),
            cost_usd: outcome.cost_usd,
            unconfirmed_vendor,
            boot: unconfirmed_vendor.and_then(|_| super::repo::boot().map(str::to_owned)),
        };
        if let Err(source) = self.append_loss(&loss) {
            let _ = writeln!(
                io::stderr(),
                "warning: could not save the disconnection of run {run}: {source}"
            );
        }
    }
}

/// Warn once on open, not on every refresh of a long-lived monitor.
pub(super) fn warn_unscoped_notes(store: &Store) {
    if let Backend::Postgres(_) = &store.backend {
        for legacy in [store.note_path(None), store.folder().join(NOTE_FILE)] {
            if legacy.exists() {
                let _ = writeln!(
                    io::stderr(),
                    "warning: {} has no recorded schema. Inspect the original database and interrupted runs before resuming. The note was kept",
                    legacy.display()
                );
            }
        }
    }
}

/// Replay under the same lock as the writers. Keep the file in place until
/// all records and the halt have committed, even if this process is killed.
pub(super) fn record_lost_runs(store: &Store) -> Result<(), Error> {
    let path = store.loss_path();
    let io = |source| Error::Io {
        path: path.clone(),
        source,
    };
    if !path.try_exists().map_err(io)? {
        return Ok(());
    }
    let _lock = store.lock_notes().map_err(io)?;
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(source) => return Err(io(source)),
    };
    let losses = parse(&path, &text)?;
    // A recorder can lose storage and fail to confirm shutdown together.
    // Never signal a saved PID or close its row while a writer survives.
    for loss in &losses {
        if let Some(pid) = loss.unconfirmed_vendor
            && !super::repo::rebooted(loss.boot.as_deref())
            && crate::process::vendor_alive(i64::from(pid))
        {
            return Err(Error::Halted {
                code: STORE_LOST.to_owned(),
                message: format!(
                    "run {} lost storage and its vendor group is still present. Check its tools before retrying",
                    loss.run
                ),
            });
        }
    }
    if !losses.is_empty() {
        match &store.backend {
            Backend::Postgres(db) => db.record_losses(&losses)?,
            Backend::Sqlite(db) => db.record_losses(&losses)?,
        }
    }
    fs::remove_file(&path).map_err(io)
}

fn parse(path: &Path, text: &str) -> Result<Vec<Loss>, Error> {
    let mut losses = Vec::new();
    for line in text.lines() {
        let Some(loss) = Loss::parse(line).filter(|loss| loss.run > 0 && loss.seconds.is_finite())
        else {
            return Err(Error::Io {
                path: path.to_owned(),
                source: io::Error::new(
                    io::ErrorKind::InvalidData,
                    "incomplete database recovery note",
                ),
            });
        };
        losses.push(loss);
    }
    Ok(losses)
}

pub(super) fn result<R: Row>(row: &R) -> Result<String, R::Error> {
    Terminal {
        status: Status::Killed,
        interruption: Some(Interruption::StoreLost),
    }
    .encode(row)
}

pub(super) fn reason(ids: &[String], cause: &str) -> String {
    format!(
        "the database could not be reached ({cause}), so run(s) {} stopped without a final report. Inspect them with `super-code show` before clearing this halt",
        ids.join(", ")
    )
}
