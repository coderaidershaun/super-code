//! Provides a local session directory and inbox, to support cooperative updates so that
//! agents in different worktrees can follow the same lead.

use rusqlite::{OptionalExtension, params};

use super::{NOW, Sqlite};
use crate::error::Error;
use crate::store::{Message, Session};

impl Sqlite {
    pub fn sessions(&self, job: &str) -> Result<Vec<Session>, Error> {
        let sql = "SELECT id, parent, resumed_from, packet, purpose, label, status, vendor, \
                   COALESCE(model_reported, model), effort, session_id, \
                   (SELECT count(*) FROM agent_message WHERE recipient = run.id AND read_at IS NULL) \
                   FROM run WHERE job = ?1 ORDER BY id";
        let sessions = self.connection.prepare(sql).and_then(|mut statement| {
            let rows = statement.query_map([job], |row| {
                Ok(Session {
                    run: row.get(0)?,
                    parent: row.get(1)?,
                    resumed_from: row.get(2)?,
                    packet: row.get(3)?,
                    purpose: row.get(4)?,
                    label: row.get(5)?,
                    status: row.get(6)?,
                    vendor: row.get(7)?,
                    model: row.get(8)?,
                    effort: row.get(9)?,
                    session_id: row.get(10)?,
                    unread: row.get(11)?,
                })
            })?;
            rows.collect()
        });
        sessions.map_err(|source| self.failure(source))
    }

    pub fn send_message(
        &self,
        recipient: i64,
        sender: Option<i64>,
        body: &str,
    ) -> Result<Option<i64>, Error> {
        let sql = format!(
            "INSERT INTO agent_message (recipient, sender, body, sent_at) \
            SELECT id, ?2, ?3, {NOW} FROM run WHERE id = ?1 AND status = 'running' RETURNING id"
        );
        self.connection
            .query_row(&sql, params![recipient, sender, body], |row| row.get(0))
            .optional()
            .map_err(|source| self.failure(source))
    }

    pub fn messages(&self, recipient: i64, all: bool) -> Result<Vec<Message>, Error> {
        let sql = "SELECT id, sender, body, sent_at, read_at FROM agent_message \
                   WHERE recipient = ?1 AND (?2 OR read_at IS NULL) ORDER BY id";
        let messages = self.connection.prepare(sql).and_then(|mut statement| {
            let rows = statement.query_map(params![recipient, all], |row| {
                Ok(Message {
                    id: row.get(0)?,
                    sender: row.get(1)?,
                    body: row.get(2)?,
                    sent_at: row.get(3)?,
                    read_at: row.get(4)?,
                })
            })?;
            rows.collect()
        });
        messages.map_err(|source| self.failure(source))
    }

    pub fn acknowledge(&self, recipient: i64, id: i64) -> Result<(), Error> {
        self.connection.execute(
            &format!("UPDATE agent_message SET read_at = {NOW} WHERE recipient = ?1 AND id = ?2 AND read_at IS NULL"),
            params![recipient, id],
        ).map(|_| ()).map_err(|source| self.failure(source))
    }
}
