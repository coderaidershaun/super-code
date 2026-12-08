//! Provides the record of halts in the run store, to support stopping all work on
//! a fault of the workflow so that every command sees the same open halt.

use postgres::Row;
use serde::Serialize;

use super::{Store, iso};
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

fn halt_of(row: &Row) -> Result<OpenHalt, postgres::Error> {
    Ok(OpenHalt {
        id: row.try_get("id")?,
        code: row.try_get("code")?,
        message: row.try_get("message")?,
        raised_by_run: row.try_get("raised_by_run")?,
        raised_at: row.try_get("raised_at")?,
        cleared_at: row.try_get("cleared_at")?,
    })
}

impl Store {
    /// Records a halt and returns its id.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn raise_halt(&self, code: &str, message: &str, run: Option<i64>) -> Result<i64, Error> {
        let sql = "INSERT INTO halt (project, code, message, raised_by_run) \
                   VALUES ($1, $2, $3, $4) RETURNING id";
        let values: [super::Param<'_>; 4] = [self.project(), &code, &message, &run];
        self.call(|client| client.query_one(sql, &values)?.try_get(0))
    }

    /// The halts not yet cleared, oldest first; with `all`, every halt.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn halts(&self, all: bool) -> Result<Vec<OpenHalt>, Error> {
        let sql = concat!(
            "SELECT id, code, message, raised_by_run, ",
            iso!("raised_at"),
            " AS raised_at, ",
            iso!("cleared_at"),
            " AS cleared_at FROM halt WHERE project = $1 AND ($2 OR cleared_at IS NULL) \
             ORDER BY id"
        );
        self.rows(sql, &[self.project(), &all], halt_of)
    }

    /// The oldest halt not yet cleared, if any.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn open_halt(&self) -> Result<Option<OpenHalt>, Error> {
        Ok(self.halts(false)?.into_iter().next())
    }

    /// Marks one halt cleared. Returns false when it was not open.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn clear_halt(&self, id: i64) -> Result<bool, Error> {
        let sql = "UPDATE halt SET cleared_at = now() \
                   WHERE project = $1 AND id = $2 AND cleared_at IS NULL";
        Ok(self.execute(sql, &[self.project(), &id])? == 1)
    }
}
