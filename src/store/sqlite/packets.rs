//! Provides the record of jobs, packets and check results in the run store, to
//! support validation that the CLI enforces so that what passed, failed or was
//! confirmed is never only an agent's memory.

use rusqlite::types::ToSql;
use rusqlite::{OptionalExtension, Row, params};
use serde_json::Value;

use super::{NOW, Sqlite};
use crate::error::Error;
use crate::store::records::{
    CheckRecord, FieldValue, JobField, JobRecord, NewCheck, PacketField, PacketRecord, StepUp,
};

impl PacketField {
    fn column(self) -> &'static str {
        match self {
            PacketField::Status => "status",
            PacketField::Decision => "decision",
            PacketField::RunId => "run_id",
            PacketField::Tree => "tree",
            PacketField::Branch => "branch",
        }
    }
}

impl JobField {
    fn column(self) -> &'static str {
        match self {
            JobField::Status => "status",
            JobField::Base => "base",
            JobField::MergedTree => "merged_tree",
            JobField::StopReason => "stop_reason",
            JobField::PolicyHash => "policy_hash",
            JobField::TableHash => "table_hash",
            JobField::ApplyMode => "apply_mode",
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
        said: row.get("said")?,
        base: row.get("base")?,
        merged_tree: row.get("merged_tree")?,
        stop_reason: row.get("stop_reason")?,
        policy_hash: row.get("policy_hash")?,
        table_hash: row.get("table_hash")?,
        apply_mode: row.get("apply_mode")?,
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
        after_run: row.get("after_run")?,
        tree_hash: row.get("tree_hash")?,
        counted: row.get("counted")?,
        at: row.get("at")?,
    })
}

impl Sqlite {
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

    /// Keeps a policy's text once, under its sha256.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn keep_policy(&self, hash: &str, text: &str) -> Result<(), Error> {
        let sql =
            format!("INSERT OR IGNORE INTO policy (hash, text, first_seen) VALUES (?1, ?2, {NOW})");
        self.change(&sql, params![hash, text]).map(|_| ())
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
    pub fn set_job(&self, id: &str, field: JobField, value: &dyn FieldValue) -> Result<(), Error> {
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
        let sql =
            "UPDATE job SET status = 'confirmed', confirmed_hash = ?2, said = ?3 WHERE id = ?1";
        self.change(sql, params![id, hash, said]).map(|_| ())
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
        value: &dyn FieldValue,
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
             by_run, after_run, tree_hash, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, \
             {NOW})"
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
            check.after_run,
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

    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn add_step_up(
        &self,
        job: &str,
        packet: &str,
        round: i64,
        check_id: &str,
        rung: i64,
    ) -> Result<(), Error> {
        let sql = format!(
            "INSERT INTO step_up (job, packet, round, check_id, rung, told_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, {NOW})"
        );
        self.change(&sql, params![job, packet, round, check_id, rung])
            .map(|_| ())
    }

    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn take_step_up(&self, job: &str, packet: &str, run: i64) -> Result<bool, Error> {
        let sql = "UPDATE step_up SET taken_by = ?3 WHERE id = (SELECT MIN(id) FROM step_up \
                   WHERE job = ?1 AND packet = ?2 AND taken_by IS NULL)";
        self.change(sql, params![job, packet, run])
            .map(|changed| changed > 0)
    }

    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn step_ups(&self, job: &str, packet: &str) -> Result<Vec<StepUp>, Error> {
        let sql = "SELECT round, check_id, rung, told_at, taken_by FROM step_up \
                   WHERE job = ?1 AND packet = ?2 ORDER BY id";
        self.rows(sql, params![job, packet], |row| {
            Ok(StepUp {
                round: row.get("round")?,
                check_id: row.get("check_id")?,
                rung: row.get("rung")?,
                told_at: row.get("told_at")?,
                taken_by: row.get("taken_by")?,
            })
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
