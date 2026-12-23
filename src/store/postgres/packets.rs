//! Provides job, packet and check records, to support verification so that the CLI can enforce
//! confirmed requirements across sessions.

use serde_json::Value;

use super::{Param, Postgres, iso};
use crate::error::Error;
use crate::store::records::{
    CheckRecord, FieldValue, JobField, JobRecord, NewCheck, PacketField, PacketRecord, StepUp,
};
use crate::store::rows;

const JOB_COLUMNS: &str = "id, dir, status, confirmed_hash, said, base, merged_tree, \
                           stop_reason::text AS stop_reason, policy_hash, table_hash, apply_mode, lead";
const PACKET_COLUMNS: &str = "job, id, label, dir, status, job_hash, fit, decision, \
                              validation_hash, run_id, tree, branch";

impl Postgres {
    pub(in crate::store) fn transition_packet(
        &self,
        packet: &PacketRecord,
        next: &str,
    ) -> Result<bool, Error> {
        let sql = "UPDATE packet SET status = $2 WHERE project = $1 AND job = $3 AND id = $4 \
                   AND status = $5 AND run_id IS NOT DISTINCT FROM $6";
        Ok(self.execute(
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
        Ok(self.execute(sql, &[self.project(), &next, &job, &previous])? == 1)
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
        let sql = "INSERT INTO job (project, id, dir, status, lead) \
                   SELECT $1, $2, $3, 'written', $4 WHERE NOT EXISTS \
                   (SELECT 1 FROM run WHERE project = $1 AND job = $2) \
                   ON CONFLICT (project, id) DO NOTHING";
        self.execute(sql, &[self.project(), &id, &dir, lead])
            .map(|changed| changed == 1)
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
        let sql = "INSERT INTO validated_commit (project, job, hash, branch) \
                   VALUES ($1, $2, $3, $4) ON CONFLICT (project, job) \
                   DO UPDATE SET hash = EXCLUDED.hash, branch = EXCLUDED.branch, at = now()";
        self.execute(sql, &[self.project(), &job, &hash, &branch])
            .map(|_| ())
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
                   WHERE project = $1 AND id = $2";
        self.execute(sql, &[self.project(), &id, &hash, &said])
            .map(|_| ())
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
                   VALUES ($1, $2, $3, $4, $5, 'written')";
        let values: [Param<'_>; 5] = [self.project(), &job, &id, &label, &dir];
        self.execute(sql, &values).map(|_| ())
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
                   WHERE project = $1 AND job = $2 AND id = $3";
        self.execute(sql, &[self.project(), &job, &id, &validation_hash])
            .map(|_| ())
    }

    /// Records one result and returns its id.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn add_check(&self, check: &NewCheck<'_>) -> Result<i64, Error> {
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
        self.call(|client| client.query_one(sql, &values)?.try_get(0))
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

    /// Why the runs of the packet whose folder is `dir` must stop now: its
    /// request was stopped, or its must was blocked more than `grace_s` ago.
    ///
    /// # Errors
    /// The errors of the store.
    pub(in crate::store) fn packet_stop(
        &self,
        dir: &str,
        grace_s: u64,
    ) -> Result<Option<String>, Error> {
        let sql = "SELECT status, (SELECT MAX(at) FROM check_record c WHERE c.project = p.project \
                   AND c.job = p.job AND c.packet = p.id AND c.result = 'blocked') \
                   <= now() - make_interval(secs => $3) \
                   FROM packet p WHERE project = $1 AND dir = $2";
        #[allow(clippy::cast_precision_loss)]
        let grace = grace_s as f64;
        let found = self.optional(sql, &[self.project(), &dir, &grace], |row| {
            Ok((
                row.try_get::<_, String>(0)?,
                row.try_get::<_, Option<bool>>(1)?,
            ))
        })?;
        Ok(match found {
            Some((status, _)) if status == "stopped" => Some("its request was stopped".to_owned()),
            Some((status, Some(true))) if status == "blocked" => {
                Some("a must of its packet is blocked".to_owned())
            }
            _ => None,
        })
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
        self.execute(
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
        let sql = "UPDATE step_up SET taken_by = $4 WHERE id = (SELECT min(id) FROM step_up \
                   WHERE project = $1 AND job = $2 AND packet = $3 AND taken_by IS NULL)";
        self.execute(sql, &[self.project(), &job, &packet, &run])
            .map(|changed| changed > 0)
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
