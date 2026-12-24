//! Provides a local session directory and inbox, to support cooperative updates so that
//! agents in different worktrees can follow the same lead.

use rusqlite::{OptionalExtension, params};

use super::{NOW, Sqlite};
use crate::error::Error;
use crate::store::rows;
use crate::store::{MailFilter, Mailbox, Message, NewMessage, Session};

impl Sqlite {
    pub(in crate::store) fn sessions(&self, job: &str) -> Result<Vec<Session>, Error> {
        let sql = "SELECT id, started_at, ended_at, duration_ms, parent, recorder_pid, resumed_from, packet, purpose, label, status, vendor, \
                   COALESCE(model_reported, model) AS model, effort, session_id, native_session_ids, cwd, step, role, interruption, \
                   (SELECT count(*) FROM agent_message WHERE recipient = run.id AND read_at IS NULL) AS unread \
                   FROM run WHERE job = ?1 ORDER BY id";
        self.rows(sql, params![job], |row| rows::session(row))
    }

    pub(in crate::store) fn queue_message(
        &self,
        message: &NewMessage<'_>,
    ) -> Result<Option<i64>, Error> {
        let (run, lead) = message.recipient.columns();
        let sql = format!(
            "INSERT INTO agent_message (recipient, lead_job, sender, body, in_reply_to, peer, sent_at)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, {NOW} FROM run r
             WHERE r.id = coalesce(?1, ?3) AND r.status = 'running'
               AND (?2 IS NULL OR r.job = ?2)
               AND (?3 IS NULL OR EXISTS (SELECT 1 FROM run s WHERE s.id = ?3
                    AND s.status = 'running' AND (s.job IS r.job OR (?6 AND EXISTS (
                        SELECT 1 FROM master_job a JOIN master_job b ON a.master = b.master
                        WHERE a.job = s.job AND b.job = r.job AND s.step = 'plan' AND r.step = 'plan'
                          AND s.purpose = 'code-lead' AND r.purpose = 'code-lead')))))
             RETURNING id"
        );
        let values = params![
            run,
            lead,
            message.sender,
            message.body,
            message.in_reply_to,
            message.peer
        ];
        self.connection
            .query_row(&sql, values, |row| row.get(0))
            .optional()
            .map_err(|source| self.failure(source))
    }

    pub(in crate::store) fn mail(
        &self,
        mailbox: Mailbox<'_>,
        filter: MailFilter,
    ) -> Result<Vec<Message>, Error> {
        let (run, lead) = mailbox.columns();
        let (all, id) = filter.columns();
        let sql = "SELECT id, sender, in_reply_to, peer, body, sent_at, read_at FROM agent_message
                   WHERE (recipient = ?1 OR lead_job = ?2)
                     AND (?3 OR read_at IS NULL) AND (?4 IS NULL OR id = ?4) ORDER BY id";
        self.rows(sql, params![run, lead, all, id], |row| rows::message(row))
    }

    pub(in crate::store) fn mark_read(&self, mailbox: Mailbox<'_>, id: i64) -> Result<(), Error> {
        let (run, lead) = mailbox.columns();
        self.connection
            .execute(
                &format!(
                    "UPDATE agent_message SET read_at = {NOW}
                      WHERE (recipient = ?1 OR lead_job = ?2) AND id = ?3 AND read_at IS NULL"
                ),
                params![run, lead, id],
            )
            .map(|_| ())
            .map_err(|source| self.failure(source))
    }

    pub(in crate::store) fn lead_unread(&self, job: &str) -> Result<i64, Error> {
        let sql = "SELECT count(*) FROM agent_message WHERE lead_job = ?1 AND read_at IS NULL";
        self.connection
            .query_row(sql, [job], |row| row.get(0))
            .map_err(|source| self.failure(source))
    }

    pub(in crate::store) fn lead_unread_counts(&self) -> Result<Vec<(String, i64)>, Error> {
        let sql = "SELECT lead_job, count(*) FROM agent_message
                   WHERE lead_job IS NOT NULL AND read_at IS NULL GROUP BY lead_job ORDER BY lead_job";
        self.rows(sql, &[], |row| Ok((row.get(0)?, row.get(1)?)))
    }
}
