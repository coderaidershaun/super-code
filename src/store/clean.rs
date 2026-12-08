//! Provides the record of each step of a job's clean-up in the run store, to support
//! a clean-up that can be run again after an interruption so that a step already done
//! is neither paid for nor reported twice.

use postgres::Row;
use serde::Serialize;
use serde_json::Value;

use super::{Param, Store};
use crate::error::Error;

/// One step of a clean-up: a lens, the audit, its fix, or the push.
#[derive(Serialize, Debug, Clone)]
pub struct CleanStep {
    pub step: String,
    pub position: i64,
    pub status: String,
    pub purpose: Option<String>,
    pub runs: Vec<i64>,
    pub commit_hash: Option<String>,
    pub detail: String,
}

/// A step to record.
pub struct NewCleanStep<'a> {
    pub job: &'a str,
    pub step: &'a str,
    pub position: i64,
    pub status: &'a str,
    pub purpose: Option<&'a str>,
    pub runs: &'a [i64],
    pub commit_hash: Option<&'a str>,
    pub detail: &'a str,
}

fn step_of(row: &Row) -> Result<CleanStep, postgres::Error> {
    let runs: Value = row.try_get("runs")?;
    Ok(CleanStep {
        step: row.try_get("step")?,
        position: row.try_get("position")?,
        status: row.try_get("status")?,
        purpose: row.try_get("purpose")?,
        runs: serde_json::from_value(runs).unwrap_or_default(),
        commit_hash: row.try_get("commit_hash")?,
        detail: row.try_get("detail")?,
    })
}

impl Store {
    /// Records a step, in place of an earlier record of the same step.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn set_clean_step(&self, step: &NewCleanStep<'_>) -> Result<(), Error> {
        let runs = Value::from(step.runs.to_vec());
        let sql = "INSERT INTO clean_step \
                   (project, job, step, position, status, purpose, runs, commit_hash, detail) \
                   VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
                   ON CONFLICT (project, job, step) DO UPDATE SET position = EXCLUDED.position, \
                   status = EXCLUDED.status, purpose = EXCLUDED.purpose, runs = EXCLUDED.runs, \
                   commit_hash = EXCLUDED.commit_hash, detail = EXCLUDED.detail, at = now()";
        let values: [Param<'_>; 9] = [
            self.project(),
            &step.job,
            &step.step,
            &step.position,
            &step.status,
            &step.purpose,
            &runs,
            &step.commit_hash,
            &step.detail,
        ];
        self.execute(sql, &values).map(|_| ())
    }

    /// The recorded steps of a job's clean-up, in order.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn clean_steps(&self, job: &str) -> Result<Vec<CleanStep>, Error> {
        let sql = "SELECT step, position, status, purpose, runs, commit_hash, detail \
                   FROM clean_step WHERE project = $1 AND job = $2 ORDER BY position";
        self.rows(sql, &[self.project(), &job], step_of)
    }
}
