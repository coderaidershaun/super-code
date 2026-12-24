//! Provides the record of halts in the run store, to support stopping all work on
//! a fault of the workflow so that every command sees the same open halt.

use rusqlite::params;

use super::{NOW, Sqlite};
use crate::error::Error;
use crate::store::records::OpenHalt;
use crate::store::rows;

impl Sqlite {
    pub(in crate::store) fn halt_launch(
        &self,
        job: &str,
        generation: i64,
        code: &str,
        message: &str,
        run: Option<i64>,
    ) -> Result<bool, Error> {
        let sql = format!(
            "INSERT INTO halt (code, message, raised_by_run, raised_at) \
             SELECT ?1, ?2, ?3, {NOW} FROM master_job j JOIN master m ON m.id = j.master \
             WHERE j.job = ?4 AND m.generation = ?5 AND NOT m.stopped"
        );
        self.connection
            .execute(&sql, params![code, message, run, job, generation])
            .map(|count| count == 1)
            .map_err(|source| self.failure(source))
    }

    /// Records a halt and returns its id.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn raise_halt(
        &self,
        code: &str,
        message: &str,
        run: Option<i64>,
    ) -> Result<i64, Error> {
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
    pub(in crate::store) fn halts(&self, all: bool) -> Result<Vec<OpenHalt>, Error> {
        let query = "SELECT * FROM halt WHERE ?1 OR cleared_at IS NULL ORDER BY id";
        self.rows(query, params![all], |row| rows::halt(row))
    }

    pub(in crate::store) fn clear_halts(&self, ids: &[i64], note: &str) -> Result<bool, Error> {
        let failure = |source| self.failure(source);
        let tx = self.connection.unchecked_transaction().map_err(failure)?;
        let sql = format!(
            "UPDATE halt SET cleared_at = {NOW}, message = message || ?2 \
             WHERE id = ?1 AND cleared_at IS NULL"
        );
        for id in ids {
            if tx.execute(&sql, params![id, note]).map_err(failure)? != 1 {
                return Ok(false);
            }
        }
        tx.commit().map_err(failure)?;
        Ok(true)
    }
}
