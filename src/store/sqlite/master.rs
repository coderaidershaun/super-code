//! Provides SQLite master assignments, to support local supervision so that a
//! crash between creating a job and launching its planner cannot lose the job.

use rusqlite::{OptionalExtension, params};

use super::Sqlite;
use crate::error::Error;
use crate::store::{Assignment, Master, MasterMember, master};

impl Sqlite {
    pub(in crate::store) fn create_master(
        &self,
        request: &str,
        config: &str,
        root: &str,
    ) -> Result<i64, Error> {
        let sql = "INSERT INTO master (request, config, root) VALUES (?1, ?2, ?3) RETURNING id";
        self.connection
            .query_row(sql, params![request, config, root], |row| row.get(0))
            .map_err(|source| self.failure(source))
    }

    pub(in crate::store) fn masters(&self) -> Result<Vec<Master>, Error> {
        self.rows("SELECT * FROM master ORDER BY id DESC", params![], |row| {
            master::master(row)
        })
    }

    pub(in crate::store) fn master(&self, id: i64) -> Result<Option<Master>, Error> {
        self.connection
            .query_row("SELECT * FROM master WHERE id = ?1", [id], |row| {
                master::master(row)
            })
            .optional()
            .map_err(|source| self.failure(source))
    }

    pub(in crate::store) fn assignments(
        &self,
        master: i64,
    ) -> Result<Vec<(String, Assignment)>, Error> {
        let sql = "SELECT * FROM master_job WHERE master = ?1 ORDER BY length(job), job";
        self.rows(sql, params![master], |row| master::assignment(row))
    }

    pub(in crate::store) fn master_members(&self) -> Result<Vec<MasterMember>, Error> {
        let sql = "SELECT m.master, m.job, m.label, s.stopped FROM master_job m JOIN master s ON s.id = m.master";
        self.rows(sql, params![], |row| master::member(row))
    }

    pub(in crate::store) fn master_for_job(&self, job: &str) -> Result<Option<i64>, Error> {
        let sql = "SELECT master FROM master_job WHERE job = ?1";
        self.connection
            .query_row(sql, [job], |row| row.get(0))
            .optional()
            .map_err(|source| self.failure(source))
    }

    pub(in crate::store) fn master_stopped(&self, job: &str) -> Result<bool, Error> {
        let sql = "SELECT EXISTS(SELECT 1 FROM master_job j JOIN master m ON m.id = j.master \
                   WHERE j.job = ?1 AND m.stopped)";
        self.connection
            .query_row(sql, [job], |row| row.get(0))
            .map_err(|source| self.failure(source))
    }

    pub(in crate::store) fn set_master_stop(
        &self,
        master: &Master,
        stopped: bool,
    ) -> Result<(), Error> {
        let sql = "UPDATE master SET stopped = ?2, \
                   generation = generation + CASE WHEN ?2 AND NOT stopped THEN 1 ELSE 0 END \
                   WHERE id = ?1 AND (generation = ?3 OR (?2 AND stopped)) \
                   AND (?2 OR NOT stopped OR NOT EXISTS \
                   (SELECT 1 FROM run r JOIN master_job j ON j.job = r.job \
                    WHERE j.master = ?1 AND r.status = 'running'))";
        let changed = self
            .connection
            .execute(sql, params![master.id, stopped, master.generation])
            .map_err(|source| self.failure(source))?;
        master::check_stop(master.id, changed == 1)
    }

    pub(in crate::store) fn assign_job(
        &self,
        id: &str,
        dir: &str,
        assignment: &Assignment,
    ) -> Result<bool, Error> {
        let failure = |source| self.failure(source);
        let tx = self.connection.unchecked_transaction().map_err(failure)?;
        let claimed = tx
            .execute(
                "INSERT INTO job (id, dir, status) SELECT ?1, ?2, 'written' \
             WHERE NOT EXISTS (SELECT 1 FROM run WHERE job = ?1) ON CONFLICT (id) DO NOTHING",
                params![id, dir],
            )
            .map_err(failure)?;
        if claimed == 0 {
            return Ok(false);
        }
        let saved = tx
            .execute(
                "INSERT INTO master_job (master, job, label, request, config) \
             SELECT id, ?2, ?3, ?4, ?5 FROM master WHERE id = ?1 AND NOT stopped",
                params![
                    assignment.master,
                    id,
                    assignment.label,
                    assignment.request,
                    assignment.config
                ],
            )
            .map_err(failure)?;
        if saved == 0 {
            return Err(master::stopped(assignment.master));
        }
        tx.commit().map_err(failure)?;
        Ok(true)
    }
}
