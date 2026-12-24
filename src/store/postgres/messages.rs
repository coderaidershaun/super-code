//! Provides project-scoped agent messages, to support a shared Postgres store so that
//! equal run numbers in two projects never share mail or sessions.

use super::{Postgres, iso};
use crate::error::Error;
use crate::store::rows;
use crate::store::{MailFilter, Mailbox, Message, NewMessage, Session};

impl Postgres {
    pub(in crate::store) fn sessions(&self, job: &str) -> Result<Vec<Session>, Error> {
        let sql = concat!(
            "SELECT id, ",
            iso!("started_at"),
            " AS started_at, ",
            iso!("ended_at"),
            " AS ended_at, duration_ms, parent, recorder_pid, resumed_from, packet, purpose, label, status, vendor, \
                   COALESCE(model_reported, model) AS model, effort, session_id, native_session_ids, cwd, step, role, interruption, \
                   (SELECT count(*) FROM agent_message WHERE project = $1 AND recipient = run.id AND read_at IS NULL) AS unread \
                   FROM run WHERE project = $1 AND job = $2 ORDER BY id"
        );
        self.rows(sql, &[self.project(), &job], rows::session)
    }

    pub(in crate::store) fn queue_message(
        &self,
        message: &NewMessage<'_>,
    ) -> Result<Option<i64>, Error> {
        let (run, lead) = message.recipient.columns();
        // A reconnect can replay an insert whose receipt went missing after commit.
        // Reserve its number first so the retry can recover the same receipt.
        let reserve = "SELECT nextval(pg_get_serial_sequence('agent_message', 'id'))";
        let id: i64 = self.call(|client| client.query_one(reserve, &[])?.try_get(0))?;
        let sql = "INSERT INTO agent_message (project, recipient, lead_job, sender, body, in_reply_to, peer, id)
                   OVERRIDING SYSTEM VALUE
                   SELECT $1, $2, $3, $4, $5, $6, $7, $8 FROM run r
                   WHERE r.project = $1 AND r.id = coalesce($2::bigint, $4::bigint) AND r.status = 'running'
                     AND ($3::text IS NULL OR r.job = $3)
                     AND ($4 IS NULL OR EXISTS (SELECT 1 FROM run s WHERE s.project = $1 AND s.id = $4
                          AND s.status = 'running' AND (s.job IS NOT DISTINCT FROM r.job OR ($7 AND EXISTS (
                              SELECT 1 FROM master_job a JOIN master_job b ON a.project = b.project AND a.master = b.master
                              WHERE a.project = $1 AND a.job = s.job AND b.job = r.job AND s.step = 'plan' AND r.step = 'plan'
                                AND s.purpose = 'code-lead' AND r.purpose = 'code-lead'))) FOR SHARE))
                   FOR SHARE ON CONFLICT (id) DO NOTHING RETURNING id";
        let inserted = self.optional(
            sql,
            &[
                self.project(),
                &run,
                &lead,
                &message.sender,
                &message.body,
                &message.in_reply_to,
                &message.peer,
                &id,
            ],
            |row| row.try_get(0),
        )?;
        if inserted.is_some() {
            return Ok(inserted);
        }
        let prior = "SELECT id FROM agent_message WHERE project = $1 AND id = $2";
        self.optional(prior, &[self.project(), &id], |row| row.try_get(0))
    }

    pub(in crate::store) fn mail(
        &self,
        mailbox: Mailbox<'_>,
        filter: MailFilter,
    ) -> Result<Vec<Message>, Error> {
        let (run, lead) = mailbox.columns();
        let (all, id) = filter.columns();
        let sql = concat!(
            "SELECT id, sender, in_reply_to, peer, body, ",
            iso!("sent_at"),
            " AS sent_at, ",
            iso!("read_at"),
            " AS read_at FROM agent_message WHERE project = $1 AND (recipient = $2 OR lead_job = $3)
             AND ($4 OR read_at IS NULL) AND ($5::bigint IS NULL OR id = $5) ORDER BY id"
        );
        self.rows(
            sql,
            &[self.project(), &run, &lead, &all, &id],
            rows::message,
        )
    }

    pub(in crate::store) fn mark_read(&self, mailbox: Mailbox<'_>, id: i64) -> Result<(), Error> {
        let (run, lead) = mailbox.columns();
        let sql = "UPDATE agent_message SET read_at = now()
                   WHERE project = $1 AND (recipient = $2 OR lead_job = $3) AND id = $4 AND read_at IS NULL";
        self.execute(sql, &[self.project(), &run, &lead, &id])
            .map(|_| ())
    }

    pub(in crate::store) fn lead_unread(&self, job: &str) -> Result<i64, Error> {
        let sql = "SELECT count(*) FROM agent_message WHERE project = $1 AND lead_job = $2 AND read_at IS NULL";
        self.call(|client| client.query_one(sql, &[self.project(), &job])?.try_get(0))
    }

    pub(in crate::store) fn lead_unread_counts(&self) -> Result<Vec<(String, i64)>, Error> {
        let sql = "SELECT lead_job, count(*) FROM agent_message WHERE project = $1
                   AND lead_job IS NOT NULL AND read_at IS NULL GROUP BY lead_job ORDER BY lead_job";
        self.rows(sql, &[self.project()], |row| {
            Ok((row.try_get(0)?, row.try_get(1)?))
        })
    }
}
