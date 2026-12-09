//! Provides the record of each step of a job's clean-up in the run store, to support
//! a clean-up that can be run again after an interruption so that a step already done
//! is neither paid for nor reported twice.

use postgres::Row;
use serde_json::Value;

use super::{Param, Postgres};
use crate::error::Error;
use crate::store::records::{CleanStep, NewCleanStep};

fn step_of(row: &Row) -> Result<CleanStep, postgres::Error> {
    let runs: Value = row.try_get("runs")?;
    Ok(CleanStep {
        step: row.try_get("step")?,
        position: row.try_get("position")?,
        status: row.try_get("status")?,
        purpose: row.try_get("purpose")?,
        runs: serde_json::from_value(runs).unwrap_or_default(),
        detail: row.try_get("detail")?,
        added: row.try_get("added")?,
        removed: row.try_get("removed")?,
    })
}

impl Postgres {
    /// Records a step, in place of an earlier record of the same step.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn set_clean_step(&self, step: &NewCleanStep<'_>) -> Result<(), Error> {
        let runs = Value::from(step.runs.to_vec());
        let sql = "INSERT INTO clean_step \
                   (project, job, step, position, status, purpose, runs, detail, added, removed) \
                   VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
                   ON CONFLICT (project, job, step) DO UPDATE SET position = EXCLUDED.position, \
                   status = EXCLUDED.status, purpose = EXCLUDED.purpose, runs = EXCLUDED.runs, \
                   detail = EXCLUDED.detail, added = EXCLUDED.added, removed = EXCLUDED.removed, \
                   at = now()";
        let values: [Param<'_>; 10] = [
            self.project(),
            &step.job,
            &step.step,
            &step.position,
            &step.status,
            &step.purpose,
            &runs,
            &step.detail,
            &step.added,
            &step.removed,
        ];
        self.execute(sql, &values).map(|_| ())
    }

    /// The recorded steps of a job's clean-up, in order.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn clean_steps(&self, job: &str) -> Result<Vec<CleanStep>, Error> {
        let sql = "SELECT step, position, status, purpose, runs, detail, added, removed \
                   FROM clean_step WHERE project = $1 AND job = $2 ORDER BY position";
        self.rows(sql, &[self.project(), &job], step_of)
    }
}
