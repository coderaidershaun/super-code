//! Provides job, packet and check records, to support verification so that the CLI can enforce
//! confirmed requirements across sessions.

use serde_json::Value;

use super::{Param, Postgres, iso};
use crate::error::Error;
use crate::store::RunStop;
use crate::store::records::{
    CheckRecord, FieldValue, JobField, JobRecord, NewCheck, PacketField, PacketRecord, StepUp,
};
use crate::store::rows;

const JOB_COLUMNS: &str = "id, dir, status, confirmed_hash, said, base, merged_tree, \
                           stop_reason::text AS stop_reason, policy_hash, table_hash, apply_mode, lead";
const PACKET_COLUMNS: &str = "job, id, label, dir, status, job_hash, fit, decision, \
                              validation_hash, run_id, tree, branch";

impl Postgres {
    pub(in crate::store) fn stop_worker(&self, job: &str, run: i64) -> Result<(), Error> {
        self.execute(
            "UPDATE run SET stop_requested = true WHERE project = $1 AND job = $2 AND id = $3 AND status = 'running'",
            &[self.project(), &job, &run],
        ).map(|_| ())
    }

    pub(in crate::store) fn stop(
        &self,
        job: &str,
        request: Option<&Value>,
        blocked: Option<(&PacketRecord, &NewCheck<'_>)>,
    ) -> Result<bool, Error> {
        let mut receipt = None;
        self.call(|client| {
            let mut tx = client.transaction()?;
            let key: [Param<'_>; 2] = [self.project(), &job];
            // A validation may be committing. Check for its receipt only after
            // taking the same job lock as admission and validation.
            tx.query_opt(
                "SELECT id FROM job WHERE project = $1 AND id = $2 FOR UPDATE",
                &key,
            )?;
            // We learn the check's identity before COMMIT. If the reply
            // went missing, only that exact row proves this block landed.
            if let Some(id) = receipt
                && tx.query_opt(
                    "SELECT 1 FROM check_record WHERE project = $1 AND job = $2 AND id = $3",
                    &[self.project(), &job, &id],
                )?.is_some()
            {
                return Ok(true);
            }
            if let Some(reason) = request {
                let stopped = tx.execute(
                    "UPDATE job SET status = 'stopped', stop_reason = COALESCE(stop_reason, $3) \
                     WHERE project = $1 AND id = $2 \
                     AND status IN ('written','confirmed','running','ended','merged','stopped') \
                     AND NOT EXISTS (SELECT 1 FROM validated_commit WHERE project = $1 AND job = $2)",
                    &[self.project(), &job, reason],
                )?;
                if stopped == 0 {
                    return Ok(false);
                }
            }
            if let Some((packet, check)) = blocked {
                let updated = tx.execute(
                    "UPDATE packet SET status = 'blocked' WHERE project = $1 AND job = $2 \
                     AND id = $3 AND status = $4 AND run_id IS NOT DISTINCT FROM $5",
                    &[self.project(), &job, &packet.id, &packet.status, &packet.run_id],
                )?;
                if updated == 0 {
                    return Ok(false);
                }
                receipt = Some(self.insert_check(&mut tx, check)?);
            }
            if request.is_some() {
                tx.execute(
                    "UPDATE packet SET status = 'stopped' WHERE project = $1 AND job = $2 \
                     AND status IN ('written','confirmed','running')",
                    &key,
                )?;
            }
            tx.commit()?;
            Ok(true)
        })
    }

    fn require_change(&self, job: &str, sql: &str, values: &[Param<'_>]) -> Result<(), Error> {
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
        let sql = "UPDATE packet SET status = $2 WHERE project = $1 AND job = $3 AND id = $4 \
                   AND status = $5 AND run_id IS NOT DISTINCT FROM $6";
        Ok(self.change(
            sql,
            &[
                self.project(),
                &next,
                &packet.job,
                &packet.id,
                &packet.status,
                &packet.run_id,
            ],
        )? == 1)
    }

    pub(in crate::store) fn transition_job(
        &self,
        job: &str,
        previous: &str,
        next: &str,
    ) -> Result<bool, Error> {
        let sql = "UPDATE job SET status = $2 WHERE project = $1 AND id = $3 AND status = $4";
        Ok(self.change(sql, &[self.project(), &next, &job, &previous])? == 1)
    }

    /// Keeps a policy's text once, under its sha256.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn keep_policy(&self, hash: &str, text: &str) -> Result<(), Error> {
        let sql = "INSERT INTO policy (project, hash, text) VALUES ($1, $2, $3) \
                   ON CONFLICT (project, hash) DO NOTHING";
        self.execute(sql, &[self.project(), &hash, &text])
            .map(|_| ())
    }

    pub(in crate::store) fn claim_job(
        &self,
        id: &str,
        dir: &str,
        lead: &serde_json::Value,
    ) -> Result<bool, Error> {
        let key = crate::store::place::new_identity(dir.as_ref())?;
        let sql = "INSERT INTO job (project, id, dir, status, lead, creation_key) \
                   SELECT $1, $2, $3, 'written', $4, $5 WHERE NOT EXISTS \
                   (SELECT 1 FROM run WHERE project = $1 AND job = $2) \
                   ON CONFLICT (project, id) DO NOTHING";
        if self.execute(sql, &[self.project(), &id, &dir, lead, &key])? == 1 {
            return Ok(true);
        }
        let saved = "SELECT 1 FROM job WHERE project = $1 AND id = $2 AND creation_key = $3";
        Ok(self
            .optional(saved, &[self.project(), &id, &key], |_| Ok(()))?
            .is_some())
    }

    /// Records a job unless it is recorded already.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn ensure_job(&self, id: &str, dir: &str) -> Result<(), Error> {
        let sql = "INSERT INTO job (project, id, dir, status) VALUES ($1, $2, $3, 'written') \
                   ON CONFLICT (project, id) DO NOTHING";
        self.execute(sql, &[self.project(), &id, &dir]).map(|_| ())
    }

    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn job(&self, id: &str) -> Result<Option<JobRecord>, Error> {
        let sql = format!("SELECT {JOB_COLUMNS} FROM job WHERE project = $1 AND id = $2");
        self.optional(&sql, &[self.project(), &id], rows::job)
    }

    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn jobs(&self) -> Result<Vec<JobRecord>, Error> {
        let sql = format!("SELECT {JOB_COLUMNS} FROM job WHERE project = $1 ORDER BY made_at, id");
        self.rows(&sql, &[self.project()], rows::job)
    }

    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn set_job(
        &self,
        id: &str,
        field: JobField,
        value: &dyn FieldValue,
    ) -> Result<(), Error> {
        let binding = match field {
            JobField::StopReason => "$3::text::jsonb",
            _ => "$3",
        };
        let sql = format!(
            "UPDATE job SET {} = {binding} WHERE project = $1 AND id = $2",
            field.column()
        );
        self.execute(&sql, &[self.project(), &id, value as Param<'_>])
            .map(|_| ())
    }

    /// Records the commit that marks a job's validation as met.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn set_validated_commit(
        &self,
        job: &str,
        hash: &str,
        branch: &str,
    ) -> Result<(), Error> {
        let sql = "WITH active AS (SELECT id FROM job WHERE project = $1 AND id = $2 \
                   AND status <> 'stopped' FOR SHARE) \
                   INSERT INTO validated_commit (project, job, hash, branch) \
                   SELECT $1, id, $3, $4 FROM active ON CONFLICT (project, job) \
                   DO UPDATE SET hash = EXCLUDED.hash, branch = EXCLUDED.branch, at = now()";
        self.require_change(job, sql, &[self.project(), &job, &hash, &branch])
    }

    /// The commit that marks a job's validation as met, when there is one.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn validated_commit(&self, job: &str) -> Result<Option<String>, Error> {
        self.optional(
            "SELECT hash FROM validated_commit WHERE project = $1 AND job = $2",
            &[self.project(), &job],
            |row| row.try_get(0),
        )
    }

    /// Records the person's confirmation of a job.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn confirm_job(
        &self,
        id: &str,
        hash: &str,
        said: &str,
    ) -> Result<(), Error> {
        let sql = "UPDATE job SET status = 'confirmed', confirmed_hash = $3, said = $4 \
                   WHERE project = $1 AND id = $2 AND status <> 'stopped'";
        self.require_change(id, sql, &[self.project(), &id, &hash, &said])
    }

    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn add_packet(
        &self,
        job: &str,
        id: &str,
        label: &str,
        dir: &str,
    ) -> Result<(), Error> {
        let sql = "INSERT INTO packet (project, job, id, label, dir, status) \
                   SELECT $1, id, $3, $4, $5, 'written' FROM job WHERE project = $1 \
                   AND id = $2 AND status <> 'stopped' FOR SHARE";
        let values: [Param<'_>; 5] = [self.project(), &job, &id, &label, &dir];
        self.require_change(job, sql, &values)
    }

    /// The packets of a job in the order they were made: `p2` before `p10`.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn packets(&self, job: &str) -> Result<Vec<PacketRecord>, Error> {
        let sql = format!(
            "SELECT {PACKET_COLUMNS} FROM packet WHERE project = $1 AND job = $2 \
             ORDER BY length(id), id"
        );
        self.rows(&sql, &[self.project(), &job], rows::packet)
    }

    /// The packet whose folder is `dir`.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn packet_by_dir(&self, dir: &str) -> Result<Option<PacketRecord>, Error> {
        let sql = format!("SELECT {PACKET_COLUMNS} FROM packet WHERE project = $1 AND dir = $2");
        self.optional(&sql, &[self.project(), &dir], rows::packet)
    }

    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn set_packet(
        &self,
        job: &str,
        id: &str,
        field: PacketField,
        value: &dyn FieldValue,
    ) -> Result<(), Error> {
        let binding = match field {
            PacketField::Decision => "$4::text::jsonb",
            _ => "$4",
        };
        let sql = format!(
            "UPDATE packet SET {} = {binding} WHERE project = $1 AND job = $2 AND id = $3",
            field.column()
        );
        self.execute(&sql, &[self.project(), &job, &id, value as Param<'_>])
            .map(|_| ())
    }

    /// Records the fitting of a packet's job.md, by the hash of the text fitted.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn set_packet_fit(
        &self,
        job: &str,
        id: &str,
        hash: &str,
        fit: &Value,
    ) -> Result<(), Error> {
        let sql = "UPDATE packet SET job_hash = $4, fit = $5 \
                   WHERE project = $1 AND job = $2 AND id = $3";
        let values: [Param<'_>; 5] = [self.project(), &job, &id, &hash, fit];
        self.execute(sql, &values).map(|_| ())
    }

    /// Records the validation the person confirmed, and marks the packet confirmed.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn confirm_packet(
        &self,
        job: &str,
        id: &str,
        validation_hash: &str,
    ) -> Result<(), Error> {
        let sql = "UPDATE packet SET status = 'confirmed', validation_hash = $4 \
                   WHERE project = $1 AND job = $2 AND id = $3 AND status <> 'stopped' \
                   AND EXISTS (SELECT 1 FROM job WHERE project = $1 AND id = $2 AND status <> 'stopped')";
        self.require_change(job, sql, &[self.project(), &job, &id, &validation_hash])
    }

    /// Records one result and returns its id.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn add_check(&self, check: &NewCheck<'_>) -> Result<i64, Error> {
        self.write_once(|tx| self.insert_check(tx, check))
    }

    fn insert_check(
        &self,
        client: &mut postgres::Transaction<'_>,
        check: &NewCheck<'_>,
    ) -> Result<i64, postgres::Error> {
        let sql = "INSERT INTO check_record (project, job, packet, check_id, result, evidence, \
                   source, phase, by_run, after_run, tree_hash) \
                   VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) RETURNING id";
        let values: [Param<'_>; 11] = [
            self.project(),
            &check.job,
            &check.packet,
            &check.check_id,
            &check.result,
            &check.evidence,
            &check.source,
            &check.phase,
            &check.by_run,
            &check.after_run,
            &check.tree_hash,
        ];
        client.query_one(sql, &values)?.try_get(0)
    }

    /// Marks a result as part of counted round `round` of the loop, on the
    /// tree `tree_hash`.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn mark_counted(
        &self,
        record: i64,
        round: i64,
        tree_hash: Option<&str>,
    ) -> Result<(), Error> {
        let sql = "UPDATE check_record SET counted = $3, tree_hash = $4 \
                   WHERE project = $1 AND id = $2";
        self.execute(sql, &[self.project(), &record, &round, &tree_hash])
            .map(|_| ())
    }

    pub(in crate::store) fn run_stop(
        &self,
        job: &str,
        packet: Option<&str>,
        grace_s: u64,
        run: Option<i64>,
    ) -> Result<Option<RunStop>, Error> {
        let sql = "SELECT j.status, p.status, COALESCE(m.stopped, false), \
                   (SELECT MAX(at) FROM check_record c WHERE c.project = p.project \
                   AND c.job = p.job AND c.packet = p.id AND c.result = 'blocked') \
                   <= now() - make_interval(secs => $4), \
                   EXISTS (SELECT 1 FROM run WHERE project = $1 AND id = $5 AND job = j.id AND stop_requested) \
                   FROM job j LEFT JOIN packet p ON p.project = j.project AND p.job = j.id AND p.id = $3 \
                   LEFT JOIN master_job a ON a.project = j.project AND a.job = j.id \
                   LEFT JOIN master m ON m.project = a.project AND m.id = a.master \
                   WHERE j.project = $1 AND j.id = $2";
        #[allow(clippy::cast_precision_loss)]
        let grace = grace_s as f64;
        self.optional(sql, &[self.project(), &job, &packet, &grace, &run], |row| {
            Ok(RunStop::from_status(
                row.try_get(0)?,
                row.try_get(1)?,
                row.try_get(2)?,
                row.try_get(3)?,
            )
            .or(row.try_get::<_, bool>(4)?.then_some(RunStop::Cleanup)))
        })
        .map(Option::flatten)
    }

    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn add_step_up(
        &self,
        job: &str,
        packet: &str,
        round: i64,
        check_id: &str,
        rung: i64,
    ) -> Result<(), Error> {
        let sql = "INSERT INTO step_up (project, job, packet, round, check_id, rung) \
                   VALUES ($1, $2, $3, $4, $5, $6)";
        self.change(
            sql,
            &[self.project(), &job, &packet, &round, &check_id, &rung],
        )
        .map(|_| ())
    }

    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn take_step_up(
        &self,
        job: &str,
        packet: &str,
        run: i64,
    ) -> Result<bool, Error> {
        self.write_once(|tx| {
            let next = "SELECT id FROM step_up WHERE project = $1 AND job = $2 AND packet = $3 \
                        AND taken_by IS NULL ORDER BY id LIMIT 1 FOR UPDATE";
            let Some(row) = tx.query_opt(next, &[self.project(), &job, &packet])? else {
                return Ok(false);
            };
            // Check for a prior claim after taking the lock. A concurrent
            // call for this run may have committed while we waited.
            let id: i64 = row.try_get(0)?;
            let claim = "UPDATE step_up SET taken_by = $3 WHERE project = $1 AND id = $2 \
                         AND taken_by IS NULL AND NOT EXISTS \
                         (SELECT 1 FROM step_up WHERE project = $1 AND taken_by = $3)";
            let changed = tx.execute(claim, &[self.project(), &id, &run])?;
            Ok(changed == 1)
        })
    }

    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn step_ups(&self, job: &str, packet: &str) -> Result<Vec<StepUp>, Error> {
        let sql = concat!(
            "SELECT round, check_id, rung, ",
            iso!("told_at"),
            " AS told_at, taken_by FROM step_up WHERE project = $1 AND job = $2 \
             AND packet = $3 ORDER BY id"
        );
        self.rows(sql, &[self.project(), &job, &packet], rows::step_up)
    }

    /// Every result of a packet, oldest first.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn checks(
        &self,
        job: &str,
        packet: &str,
    ) -> Result<Vec<CheckRecord>, Error> {
        let sql = concat!(
            "SELECT id, check_id, result, evidence, source, phase, by_run, after_run, tree_hash, \
             counted, ",
            iso!("at"),
            " AS at FROM check_record WHERE project = $1 AND job = $2 AND packet = $3 ORDER BY id"
        );
        self.rows(sql, &[self.project(), &job, &packet], rows::check)
    }
}
