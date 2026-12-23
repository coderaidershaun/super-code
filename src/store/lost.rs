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
}

impl Store {
    /// Run numbers are local to one project in one database. The endpoint
    /// used here is already stripped of passwords.
    fn note_path(&self) -> PathBuf {
        let scope = format!("{}\0{}", self.shown(), self.project.id);
        let key = Sha256::digest(scope.as_bytes());
        self.folder().join(format!("{NOTE_FILE}-{key:x}"))
    }

    fn lock_notes(&self) -> io::Result<File> {
        let lock = File::open(self.folder())?;
        lock.lock()?;
        Ok(lock)
    }

    fn append_loss(&self, run: i64, cause: &str) -> io::Result<()> {
        let _lock = self.lock_notes()?;
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.note_path())?;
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
    for path in [store.note_path(), store.folder().join(NOTE_FILE)] {
        let io = |source| Error::Io {
            path: path.clone(),
            source,
        };
        if !path.try_exists().map_err(io)? {
            continue;
        }
        let _lock = store.lock_notes().map_err(io)?;
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(source) => return Err(io(source)),
        };
        let (losses, reason) = parse(&path, &text)?;
        if !losses.is_empty() {
            db.record_losses(&losses, &reason)?;
        }
        fs::remove_file(&path).map_err(io)?;
    }
    Ok(())
}

fn parse(path: &Path, text: &str) -> Result<(Vec<Loss>, String), Error> {
    let mut losses = Vec::new();
    let mut last = "";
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
        });
        last = cause;
    }
    let ids: Vec<_> = losses.iter().map(|loss| loss.run.to_string()).collect();
    let reason = format!(
        "the database could not be reached ({last}), so run(s) {} stopped their agents \
         unrecorded; see what they left with `super-code show`, then clear this halt",
        ids.join(", ")
    );
    Ok((losses, reason))
}
