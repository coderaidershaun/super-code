//! Provides project-scoped master assignments, to support a shared store so that
//! simultaneous commands cannot assign a job twice or start work after a stop.

use super::Postgres;
use crate::error::Error;
use crate::store::{Assignment, Master, MasterMember, master, place};

impl Postgres {
    pub(in crate::store) fn create_master(
        &self,
        request: &str,
        config: &str,
        root: &str,
    ) -> Result<i64, Error> {
        let key = place::new_identity(root.as_ref())?;
        let sql = "INSERT INTO master (project, creation_key, request, config, root) \
                   VALUES ($1, $2, $3, $4, $5) ON CONFLICT (project, creation_key) \
                   DO UPDATE SET creation_key = EXCLUDED.creation_key RETURNING id";
        self.call(|client| {
            client
                .query_one(sql, &[self.project(), &key, &request, &config, &root])?
                .try_get(0)
        })
    }

    pub(in crate::store) fn masters(&self) -> Result<Vec<Master>, Error> {
        self.rows(
            "SELECT * FROM master WHERE project = $1 ORDER BY id DESC",
            &[self.project()],
            master::master,
        )
    }

    pub(in crate::store) fn master(&self, id: i64) -> Result<Option<Master>, Error> {
        self.optional(
            "SELECT * FROM master WHERE project = $1 AND id = $2",
            &[self.project(), &id],
            master::master,
        )
    }

    pub(in crate::store) fn assignments(
        &self,
        master: i64,
    ) -> Result<Vec<(String, Assignment)>, Error> {
        let sql =
            "SELECT * FROM master_job WHERE project = $1 AND master = $2 ORDER BY length(job), job";
        self.rows(sql, &[self.project(), &master], master::assignment)
    }

    pub(in crate::store) fn master_members(&self) -> Result<Vec<MasterMember>, Error> {
        let sql = "SELECT j.master, j.job, j.label, m.stopped FROM master_job j \
                   JOIN master m ON m.project = j.project AND m.id = j.master WHERE j.project = $1";
        self.rows(sql, &[self.project()], master::member)
    }

    pub(in crate::store) fn master_for_job(&self, job: &str) -> Result<Option<i64>, Error> {
        let sql = "SELECT master FROM master_job WHERE project = $1 AND job = $2";
        self.optional(sql, &[self.project(), &job], |row| row.try_get(0))
    }

    pub(in crate::store) fn master_stopped(&self, job: &str) -> Result<bool, Error> {
        let sql = "SELECT m.stopped FROM master_job j JOIN master m ON m.project = j.project AND m.id = j.master \
                   WHERE j.project = $1 AND j.job = $2";
        Ok(self
            .optional(sql, &[self.project(), &job], |row| row.try_get(0))?
            .unwrap_or(false))
    }

    pub(in crate::store) fn set_master_stop(
        &self,
        master: &Master,
        stopped: bool,
    ) -> Result<(), Error> {
        let changed = self.call(|client| {
            let mut tx = client.transaction()?;
            self.lock_admission(&mut tx)?;
            let changed = tx.execute(
                "UPDATE master SET stopped = $3, \
                 generation = generation + CASE WHEN $3 AND NOT stopped THEN 1 ELSE 0 END \
                 WHERE project = $1 AND id = $2 AND (generation = $4 OR ($3 AND stopped)) \
                 AND ($3 OR NOT stopped OR NOT EXISTS \
                 (SELECT 1 FROM run r JOIN master_job j ON j.job = r.job AND j.project = r.project \
                  WHERE j.project = $1 AND j.master = $2 AND r.status = 'running'))",
                &[self.project(), &master.id, &stopped, &master.generation],
            )?;
            tx.commit()?;
            Ok(changed)
        })?;
        master::check_stop(master.id, changed == 1)
    }

    pub(in crate::store) fn assign_job(
        &self,
        id: &str,
        dir: &str,
        assignment: &Assignment,
        generation: i64,
    ) -> Result<bool, Error> {
        self.call(|client| {
            let mut tx = client.transaction()?;
            let project = self.project();
            let args = &[project as super::Param<'_>, &assignment.master, &generation];
            let open = tx.query_opt(
                "SELECT id FROM master WHERE project = $1 AND id = $2 \
                 AND NOT stopped AND generation = $3 FOR UPDATE", args,
            )?;
            if open.is_none() {
                return Ok(Err(master::stopped(assignment.master)));
            }
            let claimed = tx.execute(
                "INSERT INTO job (project, id, dir, status) SELECT $1, $2, $3, 'written' \
                 WHERE NOT EXISTS (SELECT 1 FROM run WHERE project = $1 AND job = $2) \
                 ON CONFLICT (project, id) DO NOTHING",
                &[project, &id, &dir],
            )?;
            if claimed == 0 {
                // A reconnect may have replayed a committed allocation. Do not remove its directory.
                let saved = tx.query_opt(
                    "SELECT 1 FROM master_job WHERE project = $1 AND master = $2 AND job = $3 AND label = $4",
                    &[project, &assignment.master, &id, &assignment.label],
                )?;
                return Ok(Ok(saved.is_some()));
            }
            tx.execute(
                "INSERT INTO master_job (project, master, job, label, request, config) VALUES ($1, $2, $3, $4, $5, $6)",
                &[project, &assignment.master, &id, &assignment.label, &assignment.request, &assignment.config],
            )?;
            tx.commit()?;
            Ok(Ok(true))
        })?
    }
}

impl Postgres {
    pub(in crate::store) fn set_job_limit(
        &self,
        group: &Master,
        limit: i64,
        at: Option<&str>,
    ) -> Result<bool, Error> {
        self.write_once(|tx| {
            self.lock_admission(tx)?;
            let sql = "UPDATE master SET job_limit = $3, limit_approved_at = $4 \
                       WHERE project = $1 AND id = $2 AND generation = $5 AND job_limit = $6";
            tx.execute(
                sql,
                &[
                    self.project(),
                    &group.id,
                    &limit,
                    &at,
                    &group.generation,
                    &group.job_limit,
                ],
            )
            .map(|rows| rows == 1)
        })
    }

    pub(in crate::store) fn require_slot(&self, job: &str) -> Result<(), Error> {
        self.call(|client| self.check_limit(client, job))?
    }

    pub(super) fn check_limit(
        &self,
        client: &mut impl postgres::GenericClient,
        job: &str,
    ) -> Result<Result<(), Error>, postgres::Error> {
        let sql = "SELECT a.master, m.job_limit, j.dir, EXISTS (SELECT 1 FROM run r \
                   WHERE r.project = $1 AND r.job = j.id AND r.status = 'running') AS live \
                   FROM master_job a JOIN master m ON m.project = a.project AND m.id = a.master \
                   JOIN master_job b ON b.project = a.project AND b.master = a.master \
                   JOIN job j ON j.project = b.project AND j.id = b.job \
                   WHERE a.project = $1 AND a.job = $2 AND b.job <> $2 AND NOT EXISTS (SELECT 1 FROM run r \
                   WHERE r.project = $1 AND r.job = $2 AND r.status = 'running')";
        let others = client
            .query(sql, &[self.project(), &job])?
            .iter()
            .map(master::Sibling::read)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(master::Sibling::require_slot(&others))
    }
}
