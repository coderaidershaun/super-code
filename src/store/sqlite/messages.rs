//! Provides a local session directory and inbox, to support cooperative updates so that
//! agents in different worktrees can follow the same lead.

use rusqlite::{OptionalExtension, params};

use super::{NOW, Sqlite};
use crate::error::Error;
use crate::store::rows;
use crate::store::{Message, Session};

impl Sqlite {
    pub(in crate::store) fn sessions(&self, job: &str) -> Result<Vec<Session>, Error> {
        let sql = "SELECT id, parent, resumed_from, packet, purpose, label, status, vendor, \
                   COALESCE(model_reported, model) AS model, effort, session_id, native_session_ids, cwd, step, role, interruption, \
                   (SELECT count(*) FROM agent_message WHERE recipient = run.id AND read_at IS NULL) AS unread \
                   FROM run WHERE job = ?1 ORDER BY id";
        self.rows(sql, params![job], |row| rows::session(row))
    }

    pub(in crate::store) fn send_message(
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

    pub(in crate::store) fn messages(
        &self,
        recipient: i64,
        all: bool,
    ) -> Result<Vec<Message>, Error> {
        let sql = "SELECT id, sender, body, sent_at, read_at FROM agent_message \
                   WHERE recipient = ?1 AND (?2 OR read_at IS NULL) ORDER BY id";
        self.rows(sql, params![recipient, all], |row| rows::message(row))
    }

    pub(in crate::store) fn acknowledge(&self, recipient: i64, id: i64) -> Result<(), Error> {
        self.connection.execute(
            &format!("UPDATE agent_message SET read_at = {NOW} WHERE recipient = ?1 AND id = ?2 AND read_at IS NULL"),
            params![recipient, id],
        ).map(|_| ()).map_err(|source| self.failure(source))
    }
}
