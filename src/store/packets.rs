//! Provides the record of jobs, packets and check results in the run store, to
//! support validation that the CLI enforces so that what passed, failed or was
//! confirmed is never only an agent's memory.

use postgres::Row;
use serde::Serialize;
use serde_json::Value;

use super::{Param, Store, iso};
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
    /// What the field is set to, from the value in `$4`.
    fn assignment(self) -> &'static str {
        match self {
            PacketField::Status => "status = $4",
            PacketField::Decision => "decision = $4::text::jsonb",
            PacketField::RunId => "run_id = $4",
            PacketField::Tree => "tree = $4",
            PacketField::Branch => "branch = $4",
            PacketField::StepUpTold => "step_up_told = $4",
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
    /// What the field is set to, from the value in `$3`.
    fn assignment(self) -> &'static str {
        match self {
            JobField::Status => "status = $3",
            JobField::Base => "base = $3",
            JobField::MergedTree => "merged_tree = $3",
            JobField::StopReason => "stop_reason = $3::text::jsonb",
        }
    }
}

const JOB_COLUMNS: &str = concat!(
    "id, dir, status, confirmed_hash, ",
    iso!("confirmed_at"),
    " AS confirmed_at, said, base, merged_tree, stop_reason::text AS stop_reason"
);
const PACKET_COLUMNS: &str = "job, id, label, dir, status, job_hash, fit, decision, \
                              validation_hash, run_id, tree, branch, step_up_told";

fn job_of(row: &Row) -> Result<JobRecord, postgres::Error> {
    Ok(JobRecord {
        id: row.try_get("id")?,
        dir: row.try_get("dir")?,
        status: row.try_get("status")?,
        confirmed_hash: row.try_get("confirmed_hash")?,
        confirmed_at: row.try_get("confirmed_at")?,
        said: row.try_get("said")?,
        base: row.try_get("base")?,
        merged_tree: row.try_get("merged_tree")?,
        stop_reason: row.try_get("stop_reason")?,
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
        step_up_told: row.try_get("step_up_told")?,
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
        tree_hash: row.try_get("tree_hash")?,
        counted: row.try_get("counted")?,
        at: row.try_get("at")?,
    })
}

impl Store {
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
    pub fn set_job(&self, id: &str, field: JobField, value: Param<'_>) -> Result<(), Error> {
        let sql = format!(
            "UPDATE job SET {} WHERE project = $1 AND id = $2",
            field.assignment()
        );
        self.execute(&sql, &[self.project(), &id, value])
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
        let sql = "UPDATE job SET status = 'confirmed', confirmed_hash = $3, said = $4, \
                   confirmed_at = now() WHERE project = $1 AND id = $2";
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
        value: Param<'_>,
    ) -> Result<(), Error> {
        let sql = format!(
            "UPDATE packet SET {} WHERE project = $1 AND job = $2 AND id = $3",
            field.assignment()
        );
        self.execute(&sql, &[self.project(), &job, &id, value])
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
                   source, phase, by_run, tree_hash) \
                   VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING id";
        let values: [Param<'_>; 10] = [
            self.project(),
            &check.job,
            &check.packet,
            &check.check_id,
            &check.result,
            &check.evidence,
            &check.source,
            &check.phase,
            &check.by_run,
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

    /// Every result of a packet, oldest first.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn checks(&self, job: &str, packet: &str) -> Result<Vec<CheckRecord>, Error> {
        let sql = concat!(
            "SELECT id, check_id, result, evidence, source, phase, by_run, tree_hash, counted, ",
            iso!("at"),
            " AS at FROM check_record WHERE project = $1 AND job = $2 AND packet = $3 ORDER BY id"
        );
        self.rows(sql, &[self.project(), &job, &packet], check_of)
    }
}
