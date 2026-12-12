//! Provides the record of jobs, packets and check results in the run store, to
//! support validation that the CLI enforces so that what passed, failed or was
//! confirmed is never only an agent's memory.

use postgres::Row;
use serde_json::Value;

use super::{Param, Postgres, iso};
use crate::error::Error;
use crate::store::records::{
    CheckRecord, FieldValue, JobField, JobRecord, NewCheck, PacketField, PacketRecord, StepUp,
};

impl PacketField {
    /// What the field is set to, from the value in `$4`.
    fn assignment(self) -> &'static str {
        match self {
            PacketField::Status => "status = $4",
            PacketField::Decision => "decision = $4::text::jsonb",
            PacketField::RunId => "run_id = $4",
            PacketField::Tree => "tree = $4",
            PacketField::Branch => "branch = $4",
        }
    }
}

impl JobField {
    /// What the field is set to, from the value in `$3`.
    fn assignment(self) -> &'static str {
        match self {
            JobField::Status => "status = $3",
            JobField::Base => "base = $3",
            JobField::MergedTree => "merged_tree = $3",
            JobField::StopReason => "stop_reason = $3::text::jsonb",
            JobField::PolicyHash => "policy_hash = $3",
            JobField::TableHash => "table_hash = $3",
            JobField::ApplyMode => "apply_mode = $3",
        }
    }
}

const JOB_COLUMNS: &str = "id, dir, status, confirmed_hash, said, base, merged_tree, \
                           stop_reason::text AS stop_reason, policy_hash, table_hash, apply_mode";
const PACKET_COLUMNS: &str = "job, id, label, dir, status, job_hash, fit, decision, \
                              validation_hash, run_id, tree, branch";

fn job_of(row: &Row) -> Result<JobRecord, postgres::Error> {
    Ok(JobRecord {
        id: row.try_get("id")?,
        dir: row.try_get("dir")?,
        status: row.try_get("status")?,
        confirmed_hash: row.try_get("confirmed_hash")?,
        said: row.try_get("said")?,
        base: row.try_get("base")?,
        merged_tree: row.try_get("merged_tree")?,
        stop_reason: row.try_get("stop_reason")?,
        policy_hash: row.try_get("policy_hash")?,
        table_hash: row.try_get("table_hash")?,
        apply_mode: row.try_get("apply_mode")?,
    })
}

fn packet_of(row: &Row) -> Result<PacketRecord, postgres::Error> {
    Ok(PacketRecord {
        job: row.try_get("job")?,
        id: row.try_get("id")?,
        label: row.try_get("label")?,
        dir: row.try_get("dir")?,
        status: row.try_get("status")?,
        job_hash: row.try_get("job_hash")?,
        fit: row.try_get("fit")?,
        decision: row.try_get("decision")?,
        validation_hash: row.try_get("validation_hash")?,
        run_id: row.try_get("run_id")?,
        tree: row.try_get("tree")?,
        branch: row.try_get("branch")?,
    })
}

fn check_of(row: &Row) -> Result<CheckRecord, postgres::Error> {
    Ok(CheckRecord {
        id: row.try_get("id")?,
        check_id: row.try_get("check_id")?,
        result: row.try_get("result")?,
        evidence: row.try_get("evidence")?,
        source: row.try_get("source")?,
        phase: row.try_get("phase")?,
        by_run: row.try_get("by_run")?,
        after_run: row.try_get("after_run")?,
        tree_hash: row.try_get("tree_hash")?,
        counted: row.try_get("counted")?,
        at: row.try_get("at")?,
    })
}

impl Postgres {
    /// Keeps a policy's text once, under its sha256.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn keep_policy(&self, hash: &str, text: &str) -> Result<(), Error> {
        let sql = "INSERT INTO policy (project, hash, text) VALUES ($1, $2, $3) \
                   ON CONFLICT (project, hash) DO NOTHING";
        self.execute(sql, &[self.project(), &hash, &text])
            .map(|_| ())
    }

    /// Records a job unless it is recorded already.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn ensure_job(&self, id: &str, dir: &str) -> Result<(), Error> {
        let sql = "INSERT INTO job (project, id, dir, status) VALUES ($1, $2, $3, 'written') \
                   ON CONFLICT (project, id) DO NOTHING";
        self.execute(sql, &[self.project(), &id, &dir]).map(|_| ())
    }

    /// # Errors
    /// The errors of the store.
    pub fn job(&self, id: &str) -> Result<Option<JobRecord>, Error> {
        let sql = format!("SELECT {JOB_COLUMNS} FROM job WHERE project = $1 AND id = $2");
        self.optional(&sql, &[self.project(), &id], job_of)
    }

    /// # Errors
    /// The errors of the store.
    pub fn jobs(&self) -> Result<Vec<JobRecord>, Error> {
        let sql = format!("SELECT {JOB_COLUMNS} FROM job WHERE project = $1 ORDER BY made_at, id");
        self.rows(&sql, &[self.project()], job_of)
    }

    /// # Errors
    /// The errors of the store.
    pub fn set_job(&self, id: &str, field: JobField, value: &dyn FieldValue) -> Result<(), Error> {
        let sql = format!(
            "UPDATE job SET {} WHERE project = $1 AND id = $2",
            field.assignment()
        );
        self.execute(&sql, &[self.project(), &id, value as Param<'_>])
            .map(|_| ())
    }

    /// Records the commit that marks a job's validation as met.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn set_validated_commit(&self, job: &str, hash: &str, branch: &str) -> Result<(), Error> {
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
    pub fn validated_commit(&self, job: &str) -> Result<Option<String>, Error> {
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
    pub fn confirm_job(&self, id: &str, hash: &str, said: &str) -> Result<(), Error> {
        let sql = "UPDATE job SET status = 'confirmed', confirmed_hash = $3, said = $4 \
                   WHERE project = $1 AND id = $2";
        self.execute(sql, &[self.project(), &id, &hash, &said])
            .map(|_| ())
    }

    /// # Errors
    /// The errors of the store.
    pub fn add_packet(&self, job: &str, id: &str, label: &str, dir: &str) -> Result<(), Error> {
        let sql = "INSERT INTO packet (project, job, id, label, dir, status) \
                   VALUES ($1, $2, $3, $4, $5, 'written')";
        let values: [Param<'_>; 5] = [self.project(), &job, &id, &label, &dir];
        self.execute(sql, &values).map(|_| ())
    }

    /// The packets of a job in the order they were made: `p2` before `p10`.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn packets(&self, job: &str) -> Result<Vec<PacketRecord>, Error> {
        let sql = format!(
            "SELECT {PACKET_COLUMNS} FROM packet WHERE project = $1 AND job = $2 \
             ORDER BY length(id), id"
        );
        self.rows(&sql, &[self.project(), &job], packet_of)
    }

    /// The packet whose folder is `dir`.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn packet_by_dir(&self, dir: &str) -> Result<Option<PacketRecord>, Error> {
        let sql = format!("SELECT {PACKET_COLUMNS} FROM packet WHERE project = $1 AND dir = $2");
        self.optional(&sql, &[self.project(), &dir], packet_of)
    }

    /// # Errors
    /// The errors of the store.
    pub fn set_packet(
        &self,
        job: &str,
        id: &str,
        field: PacketField,
        value: &dyn FieldValue,
    ) -> Result<(), Error> {
        let sql = format!(
            "UPDATE packet SET {} WHERE project = $1 AND job = $2 AND id = $3",
            field.assignment()
        );
        self.execute(&sql, &[self.project(), &job, &id, value as Param<'_>])
            .map(|_| ())
    }

    /// Records the fitting of a packet's job.md, by the hash of the text fitted.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn set_packet_fit(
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
    pub fn confirm_packet(&self, job: &str, id: &str, validation_hash: &str) -> Result<(), Error> {
        let sql = "UPDATE packet SET status = 'confirmed', validation_hash = $4 \
                   WHERE project = $1 AND job = $2 AND id = $3";
        self.execute(sql, &[self.project(), &job, &id, &validation_hash])
            .map(|_| ())
    }

    /// Records one result and returns its id.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn add_check(&self, check: &NewCheck<'_>) -> Result<i64, Error> {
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
    pub fn mark_counted(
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
    pub fn packet_stop(&self, dir: &str, grace_s: u64) -> Result<Option<String>, Error> {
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
    pub fn add_step_up(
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
    pub fn take_step_up(&self, job: &str, packet: &str, run: i64) -> Result<bool, Error> {
        let sql = "UPDATE step_up SET taken_by = $4 WHERE id = (SELECT min(id) FROM step_up \
                   WHERE project = $1 AND job = $2 AND packet = $3 AND taken_by IS NULL)";
        self.execute(sql, &[self.project(), &job, &packet, &run])
            .map(|changed| changed > 0)
    }

    /// # Errors
    /// The errors of the store.
    pub fn step_ups(&self, job: &str, packet: &str) -> Result<Vec<StepUp>, Error> {
        let sql = concat!(
            "SELECT round, check_id, rung, ",
            iso!("told_at"),
            " AS told_at, taken_by FROM step_up WHERE project = $1 AND job = $2 \
             AND packet = $3 ORDER BY id"
        );
        self.rows(sql, &[self.project(), &job, &packet], |row| {
            Ok(StepUp {
                round: row.try_get("round")?,
                check_id: row.try_get("check_id")?,
                rung: row.try_get("rung")?,
                told_at: row.try_get("told_at")?,
                taken_by: row.try_get("taken_by")?,
            })
        })
    }

    /// Every result of a packet, oldest first.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn checks(&self, job: &str, packet: &str) -> Result<Vec<CheckRecord>, Error> {
        let sql = concat!(
            "SELECT id, check_id, result, evidence, source, phase, by_run, after_run, tree_hash, \
             counted, ",
            iso!("at"),
            " AS at FROM check_record WHERE project = $1 AND job = $2 AND packet = $3 ORDER BY id"
        );
        self.rows(sql, &[self.project(), &job, &packet], check_of)
    }
}
