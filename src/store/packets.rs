//! Provides the record of jobs, packets and check results in the run store, to
//! support validation that the CLI enforces so that what passed, failed or was
//! confirmed is never only an agent's memory.

use rusqlite::types::ToSql;
use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;
use serde_json::Value;

use super::{NOW, Store};
use crate::error::Error;

/// One request of a person, from its job folder on.
#[derive(Serialize, Debug, Clone)]
pub struct JobRecord {
    pub id: String,
    pub dir: String,
    pub status: String,
    pub confirmed_hash: Option<String>,
    pub confirmed_at: Option<String>,
    pub said: Option<String>,
    pub base: Option<String>,
    pub merged_tree: Option<String>,
    pub stop_reason: Option<String>,
}

/// One orchestrator's packet.
#[derive(Serialize, Debug, Clone)]
pub struct PacketRecord {
    pub job: String,
    pub id: String,
    pub label: String,
    pub dir: String,
    pub status: String,
    pub job_hash: Option<String>,
    pub fit: Option<Value>,
    pub decision: Option<Value>,
    pub validation_hash: Option<String>,
    pub run_id: Option<i64>,
    pub tree: Option<String>,
    pub branch: Option<String>,
    pub step_up_told: bool,
}

/// One result of one check.
#[derive(Serialize, Debug, Clone)]
pub struct CheckRecord {
    pub id: i64,
    pub check_id: String,
    pub result: String,
    pub evidence: String,
    pub source: String,
    pub phase: String,
    pub by_run: Option<i64>,
    pub tree_hash: Option<String>,
    /// The round of the loop this result counted in; 0 when it did not count.
    pub counted: i64,
    pub at: String,
}

/// A result to record.
pub struct NewCheck<'a> {
    pub job: &'a str,
    pub packet: &'a str,
    pub check_id: &'a str,
    pub result: &'a str,
    pub evidence: &'a str,
    pub source: &'a str,
    pub phase: &'a str,
    pub by_run: Option<i64>,
    pub tree_hash: Option<&'a str>,
}

/// A column of `packet` that a command sets on its own.
#[derive(Clone, Copy)]
pub enum PacketField {
    Status,
    Decision,
    RunId,
    Tree,
    Branch,
    StepUpTold,
}

impl PacketField {
    fn column(self) -> &'static str {
        match self {
            PacketField::Status => "status",
            PacketField::Decision => "decision",
            PacketField::RunId => "run_id",
            PacketField::Tree => "tree",
            PacketField::Branch => "branch",
            PacketField::StepUpTold => "step_up_told",
        }
    }
}

/// A column of `job` that a command sets on its own.
#[derive(Clone, Copy)]
pub enum JobField {
    Status,
    Base,
    MergedTree,
    StopReason,
}

impl JobField {
    fn column(self) -> &'static str {
        match self {
            JobField::Status => "status",
            JobField::Base => "base",
            JobField::MergedTree => "merged_tree",
            JobField::StopReason => "stop_reason",
        }
    }
}

fn json_of(row: &Row<'_>, column: &str) -> rusqlite::Result<Option<Value>> {
    let text: Option<String> = row.get(column)?;
    Ok(text.and_then(|text| serde_json::from_str(&text).ok()))
}

fn job_of(row: &Row<'_>) -> rusqlite::Result<JobRecord> {
    Ok(JobRecord {
        id: row.get("id")?,
        dir: row.get("dir")?,
        status: row.get("status")?,
        confirmed_hash: row.get("confirmed_hash")?,
        confirmed_at: row.get("confirmed_at")?,
        said: row.get("said")?,
        base: row.get("base")?,
        merged_tree: row.get("merged_tree")?,
        stop_reason: row.get("stop_reason")?,
    })
}

fn packet_of(row: &Row<'_>) -> rusqlite::Result<PacketRecord> {
    Ok(PacketRecord {
        job: row.get("job")?,
        id: row.get("id")?,
        label: row.get("label")?,
        dir: row.get("dir")?,
        status: row.get("status")?,
        job_hash: row.get("job_hash")?,
        fit: json_of(row, "fit")?,
        decision: json_of(row, "decision")?,
        validation_hash: row.get("validation_hash")?,
        run_id: row.get("run_id")?,
        tree: row.get("tree")?,
        branch: row.get("branch")?,
        step_up_told: row.get("step_up_told")?,
    })
}

fn check_of(row: &Row<'_>) -> rusqlite::Result<CheckRecord> {
    Ok(CheckRecord {
        id: row.get("id")?,
        check_id: row.get("check_id")?,
        result: row.get("result")?,
        evidence: row.get("evidence")?,
        source: row.get("source")?,
        phase: row.get("phase")?,
        by_run: row.get("by_run")?,
        tree_hash: row.get("tree_hash")?,
        counted: row.get("counted")?,
        at: row.get("at")?,
    })
}

impl Store {
    fn change(&self, sql: &str, values: &[&dyn ToSql]) -> Result<usize, Error> {
        self.connection
            .execute(sql, values)
            .map_err(|source| self.failure(source))
    }

    fn rows<T>(
        &self,
        sql: &str,
        values: &[&dyn ToSql],
        of: fn(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>, Error> {
        let rows = self.connection.prepare(sql).and_then(|mut statement| {
            let rows = statement.query_map(values, of)?;
            rows.collect::<rusqlite::Result<Vec<T>>>()
        });
        rows.map_err(|source| self.failure(source))
    }

    /// Records a job unless it is recorded already.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn ensure_job(&self, id: &str, dir: &str) -> Result<(), Error> {
        let sql = "INSERT OR IGNORE INTO job (id, dir, status) VALUES (?1, ?2, 'written')";
        self.change(sql, params![id, dir]).map(|_| ())
    }

    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn job(&self, id: &str) -> Result<Option<JobRecord>, Error> {
        let found = self
            .connection
            .query_row("SELECT * FROM job WHERE id = ?1", params![id], job_of)
            .optional();
        found.map_err(|source| self.failure(source))
    }

    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn jobs(&self) -> Result<Vec<JobRecord>, Error> {
        self.rows("SELECT * FROM job ORDER BY rowid", params![], job_of)
    }

    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn set_job(&self, id: &str, field: JobField, value: &dyn ToSql) -> Result<(), Error> {
        let sql = format!("UPDATE job SET {} = ?2 WHERE id = ?1", field.column());
        self.change(&sql, params![id, value]).map(|_| ())
    }

    /// Records the commit that marks a job's validation as met.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn set_validated_commit(&self, job: &str, hash: &str, branch: &str) -> Result<(), Error> {
        let sql = format!(
            "INSERT OR REPLACE INTO validated_commit (job, hash, branch, at) \
             VALUES (?1, ?2, ?3, {NOW})"
        );
        self.change(&sql, params![job, hash, branch]).map(|_| ())
    }

    /// The commit that marks a job's validation as met, when there is one.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn validated_commit(&self, job: &str) -> Result<Option<String>, Error> {
        let found = self
            .connection
            .query_row(
                "SELECT hash FROM validated_commit WHERE job = ?1",
                params![job],
                |row| row.get(0),
            )
            .optional();
        found.map_err(|source| self.failure(source))
    }

    /// Records the person's confirmation of a job.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn confirm_job(&self, id: &str, hash: &str, said: &str) -> Result<(), Error> {
        let sql = format!(
            "UPDATE job SET status = 'confirmed', confirmed_hash = ?2, said = ?3, \
             confirmed_at = {NOW} WHERE id = ?1"
        );
        self.change(&sql, params![id, hash, said]).map(|_| ())
    }

    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn add_packet(&self, job: &str, id: &str, label: &str, dir: &str) -> Result<(), Error> {
        let sql = "INSERT INTO packet (job, id, label, dir, status) \
                   VALUES (?1, ?2, ?3, ?4, 'written')";
        self.change(sql, params![job, id, label, dir]).map(|_| ())
    }

    /// The packets of a job in the order they were made.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn packets(&self, job: &str) -> Result<Vec<PacketRecord>, Error> {
        let sql = "SELECT * FROM packet WHERE job = ?1 ORDER BY CAST(substr(id, 2) AS INTEGER)";
        self.rows(sql, params![job], packet_of)
    }

    /// The packet whose folder is `dir`.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn packet_by_dir(&self, dir: &str) -> Result<Option<PacketRecord>, Error> {
        let found = self
            .connection
            .query_row(
                "SELECT * FROM packet WHERE dir = ?1",
                params![dir],
                packet_of,
            )
            .optional();
        found.map_err(|source| self.failure(source))
    }

    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn set_packet(
        &self,
        job: &str,
        id: &str,
        field: PacketField,
        value: &dyn ToSql,
    ) -> Result<(), Error> {
        let sql = format!(
            "UPDATE packet SET {} = ?3 WHERE job = ?1 AND id = ?2",
            field.column()
        );
        self.change(&sql, params![job, id, value]).map(|_| ())
    }

    /// Records the fitting of a packet's job.md, by the hash of the text fitted.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn set_packet_fit(
        &self,
        job: &str,
        id: &str,
        hash: &str,
        fit: &Value,
    ) -> Result<(), Error> {
        let sql = "UPDATE packet SET job_hash = ?3, fit = ?4 WHERE job = ?1 AND id = ?2";
        let fit = fit.to_string();
        self.change(sql, params![job, id, hash, fit]).map(|_| ())
    }

    /// Records the validation the person confirmed, and marks the packet confirmed.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn confirm_packet(&self, job: &str, id: &str, validation_hash: &str) -> Result<(), Error> {
        let sql = "UPDATE packet SET status = 'confirmed', validation_hash = ?3 \
                   WHERE job = ?1 AND id = ?2";
        self.change(sql, params![job, id, validation_hash])
            .map(|_| ())
    }

    /// Records one result and returns its id.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn add_check(&self, check: &NewCheck<'_>) -> Result<i64, Error> {
        let sql = format!(
            "INSERT INTO check_record (job, packet, check_id, result, evidence, source, phase, \
             by_run, tree_hash, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, {NOW})"
        );
        let values = params![
            check.job,
            check.packet,
            check.check_id,
            check.result,
            check.evidence,
            check.source,
            check.phase,
            check.by_run,
            check.tree_hash,
        ];
        self.change(&sql, values)?;
        Ok(self.connection.last_insert_rowid())
    }

    /// Marks a result as part of counted round `round` of the loop, on the
    /// tree `tree_hash`.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn mark_counted(
        &self,
        record: i64,
        round: i64,
        tree_hash: Option<&str>,
    ) -> Result<(), Error> {
        let sql = "UPDATE check_record SET counted = ?2, tree_hash = ?3 WHERE id = ?1";
        self.change(sql, params![record, round, tree_hash])
            .map(|_| ())
    }

    /// Why the runs of the packet whose folder is `dir` must stop now: its
    /// request was stopped, or its must was blocked more than `grace_s` ago.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn packet_stop(&self, dir: &str, grace_s: u64) -> Result<Option<String>, Error> {
        let sql = format!(
            "SELECT status, (SELECT MAX(at) FROM check_record c WHERE c.job = p.job \
             AND c.packet = p.id AND c.result = 'blocked') <= \
             strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-{grace_s} seconds') \
             FROM packet p WHERE dir = ?1"
        );
        let found = self
            .connection
            .query_row(&sql, params![dir], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<bool>>(1)?))
            })
            .optional()
            .map_err(|source| self.failure(source))?;
        Ok(match found {
            Some((status, _)) if status == "stopped" => Some("its request was stopped".to_owned()),
            Some((status, Some(true))) if status == "blocked" => {
                Some("a must of its packet is blocked".to_owned())
            }
            _ => None,
        })
    }

    /// Every result of a packet, oldest first.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn checks(&self, job: &str, packet: &str) -> Result<Vec<CheckRecord>, Error> {
        let sql = "SELECT * FROM check_record WHERE job = ?1 AND packet = ?2 ORDER BY id";
        self.rows(sql, params![job, packet], check_of)
    }
}
