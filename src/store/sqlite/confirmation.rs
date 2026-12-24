//! Provides SQLite confirmation writes, to support interrupted reviews
//! so that no packet can start before its whole job is approved.

use rusqlite::{Transaction, TransactionBehavior, params};

use super::Sqlite;
use crate::error::Error;
use crate::store::Confirmation;

const CONFIRM_JOB: &str = "UPDATE job SET status = 'confirmed', confirmed_hash = ?2, said = ?3 \
                   WHERE id = ?1 AND status <> 'stopped'";

const CONFIRM_PACKET: &str = "UPDATE packet SET status = 'confirmed', validation_hash = ?3 \
                   WHERE job = ?1 AND id = ?2 AND status <> 'stopped' \
                   AND EXISTS (SELECT 1 FROM job WHERE id = ?1 AND status <> 'stopped')";

impl Sqlite {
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
        self.require_change(id, CONFIRM_JOB, params![id, hash, said])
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
        self.require_change(job, CONFIRM_PACKET, params![job, id, validation_hash])
    }

    pub(in crate::store) fn confirm(&self, review: &Confirmation<'_>) -> Result<bool, Error> {
        let failure = |source| self.failure(source);
        let tx = Transaction::new_unchecked(&self.connection, TransactionBehavior::Immediate)
            .map_err(failure)?;
        if review.validations.is_empty() || self.master_stopped(review.job)? {
            return Ok(false);
        }
        let job = format!("{CONFIRM_JOB} AND status IN ('written', 'confirmed') AND base IS NULL");
        if tx
            .execute(&job, params![review.job, review.hash, review.said])
            .map_err(failure)?
            != 1
        {
            return Ok(false);
        }
        let count: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM packet WHERE job = ?1",
                [review.job],
                |row| row.get(0),
            )
            .map_err(failure)?;
        if usize::try_from(count).ok() != Some(review.validations.len()) {
            return Ok(false);
        }
        let packet =
            format!("{CONFIRM_PACKET} AND status IN ('written', 'confirmed') AND run_id IS NULL");
        for (id, hash) in &review.validations {
            if tx
                .execute(&packet, params![review.job, id, hash])
                .map_err(failure)?
                != 1
            {
                return Ok(false);
            }
        }
        tx.commit().map_err(failure)?;
        Ok(true)
    }
}
