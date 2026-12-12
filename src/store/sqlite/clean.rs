//! Provides the record of each step of a job's clean-up in the run store, to support
//! a clean-up that can be run again after an interruption so that a step already done
//! is neither paid for nor reported twice.

use rusqlite::params;

use super::{NOW, Sqlite};
use crate::error::Error;
use crate::store::records::{CleanStep, NewCleanStep};
use crate::store::rows;

impl Sqlite {
    /// Records a step, in place of an earlier record of the same step.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn set_clean_step(&self, step: &NewCleanStep<'_>) -> Result<(), Error> {
        let runs = serde_json::Value::from(step.runs.to_vec()).to_string();
        let sql = format!(
            "INSERT OR REPLACE INTO clean_step \
             (job, step, position, status, purpose, runs, detail, added, removed, at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, {NOW})"
        );
        self.connection
            .execute(
                &sql,
                params![
                    step.job,
                    step.step,
                    step.position,
                    step.status,
                    step.purpose,
                    runs,
                    step.detail,
                    step.added,
                    step.removed
                ],
            )
            .map(|_| ())
            .map_err(|source| self.failure(source))
    }

    /// The recorded steps of a job's clean-up, in order.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn clean_steps(&self, job: &str) -> Result<Vec<CleanStep>, Error> {
        let sql = "SELECT * FROM clean_step WHERE job = ?1 ORDER BY position";
        self.rows(sql, params![job], |row| rows::clean_step(row))
    }
}
