//! Provides a local record of a disconnected run, to support reconnection
//! so that a second outage cannot hide the stop or affect another database.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use super::{Backend, Store};
use crate::error::Error;
use crate::vendors::event::Event;

/// Older installations wrote one unscoped file for PostgreSQL.
const NOTE_FILE: &str = "store-lost";
pub(super) const STORE_LOST: &str = "store-lost";

pub(super) struct Loss {
    pub(super) run: i64,
    pub(super) seconds: f64,
    pub(super) event: String,
    pub(super) cause: String,
}

impl Store {
    /// A server can hold the same project and run numbers in several
    /// schemas. The displayed endpoint omits connection options and secrets.
    fn note_path(&self, schema: Option<&str>) -> PathBuf {
        let mut scope = format!("{}\0{}", self.shown(), self.project.id);
        if let Some(name) = schema {
            scope.push('\0');
            scope.push_str(name);
        }
        let key = Sha256::digest(scope.as_bytes());
        self.folder().join(format!("{NOTE_FILE}-{key:x}"))
    }

    fn lock_notes(&self) -> io::Result<File> {
        let lock = File::open(self.folder())?;
        lock.lock()?;
        Ok(lock)
    }

    fn append_loss(&self, run: i64, cause: &str) -> io::Result<()> {
        let Backend::Postgres(db) = &self.backend else {
            return Ok(());
        };
        let _lock = self.lock_notes()?;
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.note_path(Some(db.schema())))?;
        writeln!(
            file,
            "{run}\t{seconds}\t{}",
            cause.replace(['\t', '\n', '\r'], " ")
        )?;
        file.sync_data()
    }

    /// Record a lost connection locally until the stop reaches the database.
    pub fn note_lost_run(&self, run: i64, error: &Error) {
        if let Error::StoreUnreachable { cause, .. } = error
            && let Err(source) = self.append_loss(run, cause)
        {
            let _ = writeln!(
                io::stderr(),
                "warning: could not save the disconnection of run {run}: {source}"
            );
        }
    }
}

/// Replay under the same lock as the writers. Keep the file in place until
/// all records and the halt have committed, even if this process is killed.
pub(super) fn record_lost_runs(store: &Store) -> Result<(), Error> {
    let Backend::Postgres(db) = &store.backend else {
        return Ok(());
    };
    for legacy in [store.note_path(None), store.folder().join(NOTE_FILE)] {
        if legacy.exists() {
            let _ = writeln!(
                io::stderr(),
                "warning: {} has no recorded schema. Inspect the original database and interrupted runs before resuming. The note was kept",
                legacy.display()
            );
        }
    }
    let path = store.note_path(Some(db.schema()));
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
    if !losses.is_empty() {
        db.record_losses(&losses)?;
    }
    fs::remove_file(&path).map_err(io)
}

fn parse(path: &Path, text: &str) -> Result<Vec<Loss>, Error> {
    let mut losses = Vec::new();
    for line in text.lines() {
        let mut parts = line.splitn(3, '\t');
        let (Some(Ok(run)), Some(Ok(seconds)), Some(cause)) = (
            parts.next().map(str::parse::<i64>),
            parts.next().map(str::parse::<f64>),
            parts.next(),
        ) else {
            return Err(Error::Io {
                path: path.to_owned(),
                source: io::Error::new(
                    io::ErrorKind::InvalidData,
                    "incomplete database recovery note",
                ),
            });
        };
        let message = format!(
            "super-code stopped the agent: the database could not be reached ({cause}), \
             so nothing more of this run could be recorded"
        );
        let event = serde_json::json!(Event::Error { message }).to_string();
        losses.push(Loss {
            run,
            seconds,
            event,
            cause: cause.to_owned(),
        });
    }
    Ok(losses)
}

pub(super) fn reason(ids: &[String], cause: &str) -> String {
    format!(
        "the database could not be reached ({cause}), so run(s) {} stopped without a final report. Inspect them with `super-code show` before clearing this halt",
        ids.join(", ")
    )
}
