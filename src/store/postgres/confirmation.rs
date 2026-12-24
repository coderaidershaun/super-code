//! Provides PostgreSQL confirmation writes, to support interrupted reviews
//! so that no packet can start before its whole job is approved.

use super::Postgres;
use crate::error::Error;
use crate::store::Confirmation;

const CONFIRM_JOB: &str = "UPDATE job SET status = 'confirmed', confirmed_hash = $3, said = $4 \
                   WHERE project = $1 AND id = $2 AND status <> 'stopped'";

const CONFIRM_PACKET: &str = "UPDATE packet SET status = 'confirmed', validation_hash = $4 \
                   WHERE project = $1 AND job = $2 AND id = $3 AND status <> 'stopped' \
                   AND EXISTS (SELECT 1 FROM job WHERE project = $1 AND id = $2 AND status <> 'stopped')";

impl Postgres {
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
        self.require_change(id, CONFIRM_JOB, &[self.project(), &id, &hash, &said])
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
        self.require_change(
            job,
            CONFIRM_PACKET,
            &[self.project(), &job, &id, &validation_hash],
        )
    }

    pub(in crate::store) fn confirm(&self, review: &Confirmation<'_>) -> Result<bool, Error> {
        self.call(|client| {
            let mut tx = client.transaction()?;
            self.lock_admission(&mut tx)?;
            let project = self.project();
            let job = format!(
                "{CONFIRM_JOB} AND status IN ('written', 'confirmed') AND base IS NULL \
                 AND NOT EXISTS (SELECT 1 FROM master_job j JOIN master m \
                   ON m.project = j.project AND m.id = j.master \
                   WHERE j.project = $1 AND j.job = $2 AND m.stopped)"
            );
            if tx.execute(&job, &[project, &review.job, &review.hash, &review.said])? != 1 {
                return Ok(false);
            }
            // Packet creation takes a share lock on the job. Count after
            // claiming it so the review cannot omit a newly inserted packet.
            let count: i64 = tx
                .query_one(
                    "SELECT COUNT(*) FROM packet WHERE project = $1 AND job = $2",
                    &[project, &review.job],
                )?
                .try_get(0)?;
            if count == 0 || usize::try_from(count).ok() != Some(review.validations.len()) {
                return Ok(false);
            }
            let packet = format!(
                "{CONFIRM_PACKET} AND status IN ('written', 'confirmed') AND run_id IS NULL"
            );
            for (id, hash) in &review.validations {
                if tx.execute(&packet, &[project, &review.job, id, hash])? != 1 {
                    return Ok(false);
                }
            }
            tx.commit()?;
            Ok(true)
        })
    }
}
