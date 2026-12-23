//! Provides the record of halts in the run store, to support stopping all work on
//! a fault of the workflow so that every command sees the same open halt.

use super::{Postgres, iso};
use crate::error::Error;
use crate::store::records::OpenHalt;
use crate::store::rows;

impl Postgres {
    pub(in crate::store) fn halt_launch(
        &self,
        job: &str,
        generation: i64,
        code: &str,
        message: &str,
        run: Option<i64>,
    ) -> Result<bool, Error> {
        let sql = "INSERT INTO halt (project, code, message, raised_by_run) \
                   SELECT $1, $2, $3, $4 FROM master_job j \
                   JOIN master m ON m.project = j.project AND m.id = j.master \
                   WHERE j.project = $1 AND j.job = $5 AND m.generation = $6 AND NOT m.stopped";
        self.write_once(|tx| {
            self.lock_admission(tx)?;
            let count = tx.execute(
                sql,
                &[self.project(), &code, &message, &run, &job, &generation],
            )?;
            Ok(count == 1)
        })
    }

    /// Records a halt and returns its id.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn raise_halt(
        &self,
        code: &str,
        message: &str,
        run: Option<i64>,
    ) -> Result<i64, Error> {
        let sql = "INSERT INTO halt (project, code, message, raised_by_run) \
                   VALUES ($1, $2, $3, $4) RETURNING id";
        let values: [super::Param<'_>; 4] = [self.project(), &code, &message, &run];
        self.write_once(|client| client.query_one(sql, &values)?.try_get(0))
    }

    /// The halts not yet cleared, oldest first; with `all`, every halt.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn halts(&self, all: bool) -> Result<Vec<OpenHalt>, Error> {
        let sql = concat!(
            "SELECT id, code, message, raised_by_run, ",
            iso!("raised_at"),
            " AS raised_at, ",
            iso!("cleared_at"),
            " AS cleared_at FROM halt WHERE project = $1 AND ($2 OR cleared_at IS NULL) \
             ORDER BY id"
        );
        self.rows(sql, &[self.project(), &all], rows::halt)
    }

    /// The oldest halt not yet cleared, if any.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn open_halt(&self) -> Result<Option<OpenHalt>, Error> {
        Ok(self.halts(false)?.into_iter().next())
    }

    /// Marks one halt cleared. Returns false when it was not open.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn clear_halt(&self, id: i64) -> Result<bool, Error> {
        let sql = "UPDATE halt SET cleared_at = now() \
                   WHERE project = $1 AND id = $2 AND cleared_at IS NULL";
        Ok(self.change(sql, &[self.project(), &id])? == 1)
    }
}
