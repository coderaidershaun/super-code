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

    pub(in crate::store) fn clear_halts(&self, ids: &[i64], note: &str) -> Result<bool, Error> {
        let sql = "UPDATE halt SET cleared_at = now(), message = message || $3 \
                   WHERE project = $1 AND id = ANY($2) AND cleared_at IS NULL";
        self.write_once(|tx| {
            // Keep the outcome of a stale review in the outer transaction
            // even when we must undo the entire group at this savepoint.
            let mut group = tx.transaction()?;
            let count = group.execute(sql, &[self.project(), &ids, &note])?;
            if count != ids.len() as u64 {
                group.rollback()?;
                return Ok(false);
            }
            group.commit()?;
            Ok(true)
        })
    }
}
