//! Provides the one local note of a run that lost its database, to support a store
//! that can go away mid-run so that what the run could not record is recorded, and
//! work halts, as soon as the database is back.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

use super::Store;
use crate::error::Error;
use crate::vendors::event::Event;

/// The note in the project's `.super-code` folder: a line for each run that
/// stopped its agent because the database could not be reached.
const NOTE_FILE: &str = "store-lost";
/// The code of the halt the note becomes.
pub const STORE_LOST: &str = "store-lost";

impl Store {
    /// Notes that `run` stopped its agent because the store could not be
    /// reached, for the next command that reaches it to record. Any other
    /// error is no loss of the store and is not noted.
    pub fn note_lost_run(&self, run: i64, error: &Error) {
        let Error::StoreUnreachable { cause, .. } = error else {
            return;
        };
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let line = format!("{run}\t{seconds}\t{}\n", cause.replace(['\t', '\n'], " "));
        // Nowhere is left to report a failure to write it: the store is gone.
        let _ = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.folder().join(NOTE_FILE))
            .and_then(|mut file| file.write_all(line.as_bytes()));
    }
}

/// Records each noted run as killed with the reason, raises one halt for
/// them, and removes the note. The note is first taken by a rename, so two
/// commands that start at once do not both record it.
///
/// # Errors
/// The errors of the store.
pub(super) fn record_lost_runs(store: &Store) -> Result<(), Error> {
    let note = store.folder().join(NOTE_FILE);
    if !note.exists() {
        return Ok(());
    }
    let taken = store
        .folder()
        .join(format!(".{NOTE_FILE}.{}", std::process::id()));
    if fs::rename(&note, &taken).is_err() {
        return Ok(());
    }
    let text = fs::read_to_string(&taken).unwrap_or_default();
    let mut runs = Vec::new();
    let mut last = None;
    for line in text.lines() {
        let mut parts = line.splitn(3, '\t');
        let (Some(Ok(run)), Some(Ok(seconds)), Some(cause)) = (
            parts.next().map(str::parse::<i64>),
            parts.next().map(str::parse::<f64>),
            parts.next(),
        ) else {
            continue;
        };
        let message = format!(
            "super-code stopped the agent: the database could not be reached ({cause}), \
             so nothing more of this run could be recorded"
        );
        let body = serde_json::to_string(&Event::Error { message })
            .expect("an event of strings always encodes");
        store.add_event(run, &body)?;
        store.execute(
            "UPDATE run SET status = 'killed', ended_at = to_timestamp($3) \
             WHERE project = $1 AND id = $2 AND status = 'running'",
            &[store.project(), &run, &seconds],
        )?;
        runs.push(run.to_string());
        last = Some(cause.to_owned());
    }
    if let Some(cause) = last {
        let message = format!(
            "the database could not be reached ({cause}), so run(s) {} stopped their agents \
             unrecorded; see what they left with `super-code show`, then clear this halt",
            runs.join(", ")
        );
        store.raise_halt(STORE_LOST, &message, None)?;
    }
    let _ = fs::remove_file(&taken);
    Ok(())
}
