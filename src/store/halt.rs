//! Provides the record of halts in the run store, to support stopping all work on
//! a fault of the workflow so that every command sees the same open halt.

use rusqlite::{Row, params};
use serde::Serialize;

use super::{NOW, Store};
use crate::error::Error;

/// A halt as the store holds it.
#[derive(Serialize, Debug, Clone)]
pub struct OpenHalt {
    pub id: i64,
    pub code: String,
    pub message: String,
    pub raised_by_run: Option<i64>,
    pub raised_at: String,
    pub cleared_at: Option<String>,
}

fn halt_of(row: &Row<'_>) -> rusqlite::Result<OpenHalt> {
    Ok(OpenHalt {
        id: row.get("id")?,
        code: row.get("code")?,
        message: row.get("message")?,
        raised_by_run: row.get("raised_by_run")?,
        raised_at: row.get("raised_at")?,
        cleared_at: row.get("cleared_at")?,
    })
}

impl Store {
    /// Records a halt and returns its id.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn raise_halt(&self, code: &str, message: &str, run: Option<i64>) -> Result<i64, Error> {
        let inserted = self.connection.execute(
            &format!(
                "INSERT INTO halt (code, message, raised_by_run, raised_at) \
                 VALUES (?1, ?2, ?3, {NOW})"
            ),
            params![code, message, run],
        );
        inserted
            .map(|_| self.connection.last_insert_rowid())
            .map_err(|source| self.failure(source))
    }

    /// The halts not yet cleared, oldest first; with `all`, every halt.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn halts(&self, all: bool) -> Result<Vec<OpenHalt>, Error> {
        let query = "SELECT * FROM halt WHERE ?1 OR cleared_at IS NULL ORDER BY id";
        let halts = self.connection.prepare(query).and_then(|mut statement| {
            let rows = statement.query_map(params![all], halt_of)?;
            rows.collect::<rusqlite::Result<Vec<OpenHalt>>>()
        });
        halts.map_err(|source| self.failure(source))
    }

    /// The oldest halt not yet cleared, if any.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn open_halt(&self) -> Result<Option<OpenHalt>, Error> {
        Ok(self.halts(false)?.into_iter().next())
    }

    /// Marks one halt cleared. Returns false when it was not open.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn clear_halt(&self, id: i64) -> Result<bool, Error> {
        let cleared = self.connection.execute(
            &format!("UPDATE halt SET cleared_at = {NOW} WHERE id = ?1 AND cleared_at IS NULL"),
            params![id],
        );
        cleared
            .map(|changed| changed == 1)
            .map_err(|source| self.failure(source))
    }
}
