//! Provides job, packet and check records, to support verification so that the CLI can enforce
//! confirmed requirements across sessions.

use rusqlite::types::ToSql;
use rusqlite::{OptionalExtension, params};
use serde_json::Value;

use super::{NOW, Sqlite};
use crate::error::Error;
use crate::store::RunStop;
use crate::store::records::{
    CheckRecord, FieldValue, JobField, JobRecord, NewCheck, PacketField, PacketRecord, StepUp,
};
use crate::store::rows;

impl Sqlite {
    pub(in crate::store) fn stop(
        &self,
        job: &str,
        request: Option<&Value>,
        blocked: Option<(&PacketRecord, &NewCheck<'_>)>,
    ) -> Result<bool, Error> {
        let tx = self
            .connection
            .unchecked_transaction()
            .map_err(|e| self.failure(e))?;
        if let Some(reason) = request {
            let stopped = self.change(
                "UPDATE job SET status = 'stopped', stop_reason = COALESCE(stop_reason, ?2) \
                 WHERE id = ?1 AND status IN ('written','confirmed','running','ended','merged','stopped') \
                 AND NOT EXISTS (SELECT 1 FROM validated_commit WHERE job = ?1)",
                params![job, reason.to_string()],
            )?;
            if stopped == 0 {
                return Ok(false);
            }
        }
        if let Some((packet, check)) = blocked {
            if !self.transition_packet(packet, "blocked")? {
                return Ok(false);
            }
            self.add_check(check)?;
        }
        if request.is_some() {
            self.change(
                "UPDATE packet SET status = 'stopped' WHERE job = ?1 \
                 AND status IN ('written','confirmed','running')",
                params![job],
            )?;
        }
        tx.commit().map_err(|e| self.failure(e))?;
        Ok(true)
    }

    /// The insert already holds the write lock. A refusal rolls back that insert.
    pub(super) fn check_registration(
        &self,
        job: &str,
        packet: Option<&str>,
        generation: Option<i64>,
    ) -> Result<(), Error> {
        if let Some(reason) = self.run_stop(job, packet, 0, None)? {
            return Err(reason.refusal(job));
        }
        if let Some(expected) = generation {
            let sql = "SELECT generation FROM master m JOIN master_job a ON a.master = m.id WHERE a.job = ?1";
            let current = self
                .connection
                .query_row(sql, [job], |row| row.get::<_, i64>(0))
                .optional()
                .map_err(|e| self.failure(e))?;
            if current != Some(expected) {
                return Err(RunStop::OldLaunch.refusal(job));
            }
        }
        Ok(())
    }

    pub(in crate::store) fn stop_worker(&self, job: &str, run: i64) -> Result<(), Error> {
        self.change(
            "UPDATE run SET stop_requested = 1 WHERE job = ?1 AND id = ?2 AND status = 'running'",
            params![job, run],
        )
        .map(|_| ())
    }

    fn require_change(&self, job: &str, sql: &str, values: &[&dyn ToSql]) -> Result<(), Error> {
        if self.change(sql, values)? == 0 {
            return Err(RunStop::Request.refusal(job));
        }
        Ok(())
    }

    pub(in crate::store) fn transition_packet(
        &self,
        packet: &PacketRecord,
        next: &str,
    ) -> Result<bool, Error> {
        let sql = "UPDATE packet SET status = ?1 WHERE job = ?2 AND id = ?3 \
                   AND status = ?4 AND run_id IS ?5";
        Ok(self.change(
            sql,
            params![next, packet.job, packet.id, packet.status, packet.run_id],
        )? == 1)
    }

    pub(in crate::store) fn transition_job(
        &self,
        job: &str,
        previous: &str,
        next: &str,
    ) -> Result<bool, Error> {
        let sql = "UPDATE job SET status = ?1 WHERE id = ?2 AND status = ?3";
        Ok(self.change(sql, params![next, job, previous])? == 1)
    }

    fn change(&self, sql: &str, values: &[&dyn ToSql]) -> Result<usize, Error> {
        self.connection
            .execute(sql, values)
            .map_err(|source| self.failure(source))
    }

    /// Keeps a policy's text once, under its sha256.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn keep_policy(&self, hash: &str, text: &str) -> Result<(), Error> {
        let sql =
            format!("INSERT OR IGNORE INTO policy (hash, text, first_seen) VALUES (?1, ?2, {NOW})");
        self.change(&sql, params![hash, text]).map(|_| ())
    }

    pub(in crate::store) fn claim_job(
        &self,
        id: &str,
        dir: &str,
        lead: &serde_json::Value,
    ) -> Result<bool, Error> {
        let sql = "INSERT INTO job (id, dir, status, lead) \
                   SELECT ?1, ?2, 'written', ?3 WHERE NOT EXISTS \
                   (SELECT 1 FROM run WHERE job = ?1) ON CONFLICT (id) DO NOTHING";
        self.change(sql, params![id, dir, lead.to_string()])
            .map(|changed| changed == 1)
    }

    /// Records a job unless it is recorded already.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn ensure_job(&self, id: &str, dir: &str) -> Result<(), Error> {
        let sql = "INSERT OR IGNORE INTO job (id, dir, status) VALUES (?1, ?2, 'written')";
        self.change(sql, params![id, dir]).map(|_| ())
    }

    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn job(&self, id: &str) -> Result<Option<JobRecord>, Error> {
        let found = self
            .connection
            .query_row("SELECT * FROM job WHERE id = ?1", params![id], |row| {
                rows::job(row)
            })
            .optional();
        found.map_err(|source| self.failure(source))
    }

    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn jobs(&self) -> Result<Vec<JobRecord>, Error> {
        self.rows("SELECT * FROM job ORDER BY rowid", params![], |row| {
            rows::job(row)
        })
    }

    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn set_job(
        &self,
        id: &str,
        field: JobField,
        value: &dyn FieldValue,
    ) -> Result<(), Error> {
        let sql = format!("UPDATE job SET {} = ?2 WHERE id = ?1", field.column());
        self.change(&sql, params![id, value]).map(|_| ())
    }

    /// Records the commit that marks a job's validation as met.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn set_validated_commit(
        &self,
        job: &str,
        hash: &str,
        branch: &str,
    ) -> Result<(), Error> {
        let sql = format!(
            "INSERT OR REPLACE INTO validated_commit (job, hash, branch, at) \
             SELECT id, ?2, ?3, {NOW} FROM job WHERE id = ?1 AND status <> 'stopped'"
        );
        self.require_change(job, &sql, params![job, hash, branch])
    }

    /// The commit that marks a job's validation as met, when there is one.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn validated_commit(&self, job: &str) -> Result<Option<String>, Error> {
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
    pub(in crate::store) fn confirm_job(
        &self,
        id: &str,
        hash: &str,
        said: &str,
    ) -> Result<(), Error> {
        let sql = "UPDATE job SET status = 'confirmed', confirmed_hash = ?2, said = ?3 \
                   WHERE id = ?1 AND status <> 'stopped'";
        self.require_change(id, sql, params![id, hash, said])
    }

    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn add_packet(
        &self,
        job: &str,
        id: &str,
        label: &str,
        dir: &str,
    ) -> Result<(), Error> {
        let sql = "INSERT INTO packet (job, id, label, dir, status) \
                   SELECT id, ?2, ?3, ?4, 'written' FROM job WHERE id = ?1 AND status <> 'stopped'";
        self.require_change(job, sql, params![job, id, label, dir])
    }

    /// The packets of a job in the order they were made.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn packets(&self, job: &str) -> Result<Vec<PacketRecord>, Error> {
        let sql = "SELECT * FROM packet WHERE job = ?1 ORDER BY CAST(substr(id, 2) AS INTEGER)";
        self.rows(sql, params![job], |row| rows::packet(row))
    }

    /// The packet whose folder is `dir`.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn packet_by_dir(&self, dir: &str) -> Result<Option<PacketRecord>, Error> {
        let found = self
            .connection
            .query_row("SELECT * FROM packet WHERE dir = ?1", params![dir], |row| {
                rows::packet(row)
            })
            .optional();
        found.map_err(|source| self.failure(source))
    }

    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn set_packet(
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
    pub(in crate::store) fn set_packet_fit(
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
    pub(in crate::store) fn confirm_packet(
        &self,
        job: &str,
        id: &str,
        validation_hash: &str,
    ) -> Result<(), Error> {
        let sql = "UPDATE packet SET status = 'confirmed', validation_hash = ?3 \
                   WHERE job = ?1 AND id = ?2 AND status <> 'stopped' \
                   AND EXISTS (SELECT 1 FROM job WHERE id = ?1 AND status <> 'stopped')";
        self.require_change(job, sql, params![job, id, validation_hash])
    }

    /// Records one result and returns its id.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn add_check(&self, check: &NewCheck<'_>) -> Result<i64, Error> {
        let sql = format!(
            "INSERT INTO check_record (job, packet, check_id, result, evidence, source, phase, \
             by_run, after_run, tree_hash, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, \
             {NOW}) RETURNING id"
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
        self.connection
            .query_row(&sql, values, |row| row.get(0))
            .map_err(|source| self.failure(source))
    }

    /// Marks a result as part of counted round `round` of the loop, on the
    /// tree `tree_hash`.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn mark_counted(
        &self,
        record: i64,
        round: i64,
        tree_hash: Option<&str>,
    ) -> Result<(), Error> {
        let sql = "UPDATE check_record SET counted = ?2, tree_hash = ?3 WHERE id = ?1";
        self.change(sql, params![record, round, tree_hash])
            .map(|_| ())
    }

    pub(in crate::store) fn run_stop(
        &self,
        job: &str,
        packet: Option<&str>,
        grace_s: u64,
        run: Option<i64>,
    ) -> Result<Option<RunStop>, Error> {
        let sql = format!(
            "SELECT j.status, p.status, COALESCE(m.stopped, 0), \
             (SELECT MAX(at) FROM check_record c WHERE c.job = p.job \
             AND c.packet = p.id AND c.result = 'blocked') <= \
             strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-{grace_s} seconds'), \
             EXISTS (SELECT 1 FROM run WHERE id = ?3 AND job = j.id AND stop_requested) \
             FROM job j LEFT JOIN packet p ON p.job = j.id AND p.id = ?2 \
             LEFT JOIN master_job a ON a.job = j.id LEFT JOIN master m ON m.id = a.master \
             WHERE j.id = ?1"
        );
        self.connection
            .query_row(&sql, params![job, packet, run], |row| {
                Ok(RunStop::from_status(
                    &row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?.as_deref(),
                    row.get(2)?,
                    row.get(3)?,
                )
                .or(row.get::<_, bool>(4)?.then_some(RunStop::Cleanup)))
            })
            .optional()
            .map(Option::flatten)
            .map_err(|source| self.failure(source))
    }

    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn add_step_up(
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
    pub(in crate::store) fn take_step_up(
        &self,
        job: &str,
        packet: &str,
        run: i64,
    ) -> Result<bool, Error> {
        let sql = "UPDATE step_up SET taken_by = ?3 WHERE taken_by IS NULL \
                   AND NOT EXISTS (SELECT 1 FROM step_up WHERE taken_by = ?3) \
                   AND id = (SELECT MIN(id) FROM step_up WHERE job = ?1 AND packet = ?2 \
                   AND taken_by IS NULL)";
        self.change(sql, params![job, packet, run])
            .map(|changed| changed > 0)
    }

    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn step_ups(&self, job: &str, packet: &str) -> Result<Vec<StepUp>, Error> {
        let sql = "SELECT round, check_id, rung, told_at, taken_by FROM step_up \
                   WHERE job = ?1 AND packet = ?2 ORDER BY id";
        self.rows(sql, params![job, packet], |row| rows::step_up(row))
    }

    /// Every result of a packet, oldest first.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub(in crate::store) fn checks(
        &self,
        job: &str,
        packet: &str,
    ) -> Result<Vec<CheckRecord>, Error> {
        let sql = "SELECT * FROM check_record WHERE job = ?1 AND packet = ?2 ORDER BY id";
        self.rows(sql, params![job, packet], |row| rows::check(row))
    }
}
