//! Provides the record of each step of a job's clean-up in the run store, to support
//! a clean-up that can be run again after an interruption so that a step already done
//! is neither paid for nor reported twice.

use rusqlite::{Row, params};
use serde::Serialize;

use super::{NOW, Store};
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

fn step_of(row: &Row<'_>) -> rusqlite::Result<CleanStep> {
    let runs: String = row.get("runs")?;
    Ok(CleanStep {
        step: row.get("step")?,
        position: row.get("position")?,
        status: row.get("status")?,
        purpose: row.get("purpose")?,
        runs: serde_json::from_str(&runs).unwrap_or_default(),
        commit_hash: row.get("commit_hash")?,
        detail: row.get("detail")?,
    })
}

impl Store {
    /// Records a step, in place of an earlier record of the same step.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn set_clean_step(&self, step: &NewCleanStep<'_>) -> Result<(), Error> {
        let runs = serde_json::Value::from(step.runs.to_vec()).to_string();
        let sql = format!(
            "INSERT OR REPLACE INTO clean_step \
             (job, step, position, status, purpose, runs, commit_hash, detail, at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, {NOW})"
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
                    step.commit_hash,
                    step.detail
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
        let steps = self
            .connection
            .prepare("SELECT * FROM clean_step WHERE job = ?1 ORDER BY position")
            .and_then(|mut statement| {
                let rows = statement.query_map(params![job], step_of)?;
                rows.collect::<rusqlite::Result<Vec<CleanStep>>>()
            });
        steps.map_err(|source| self.failure(source))
    }
}
