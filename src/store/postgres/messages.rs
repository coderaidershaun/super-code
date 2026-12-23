//! Provides project-scoped agent messages, to support a shared Postgres store so that
//! equal run numbers in two projects never share mail or sessions.

use super::{Postgres, iso};
use crate::error::Error;
use crate::store::rows;
use crate::store::{Message, Session};

impl Postgres {
    pub(in crate::store) fn sessions(&self, job: &str) -> Result<Vec<Session>, Error> {
        let sql = "SELECT id, parent, resumed_from, packet, purpose, label, status, vendor, \
                   COALESCE(model_reported, model) AS model, effort, session_id, native_session_ids, cwd, step, role, interruption, \
                   (SELECT count(*) FROM agent_message WHERE project = $1 AND recipient = run.id AND read_at IS NULL) AS unread \
                   FROM run WHERE project = $1 AND job = $2 ORDER BY id";
        self.rows(sql, &[self.project(), &job], rows::session)
    }

    pub(in crate::store) fn send_message(
        &self,
        recipient: i64,
        sender: Option<i64>,
        body: &str,
    ) -> Result<Option<i64>, Error> {
        let sql = "INSERT INTO agent_message (project, recipient, sender, body) \
            SELECT project, id, $3, $4 FROM run WHERE project = $1 AND id = $2 AND status = 'running' RETURNING id";
        self.optional(sql, &[self.project(), &recipient, &sender, &body], |row| {
            row.try_get(0)
        })
    }

    pub(in crate::store) fn messages(
        &self,
        recipient: i64,
        all: bool,
    ) -> Result<Vec<Message>, Error> {
        let sql = concat!(
            "SELECT id, sender, body, ",
            iso!("sent_at"),
            " AS sent_at, ",
            iso!("read_at"),
            " AS read_at FROM agent_message WHERE project = $1 AND recipient = $2 AND ($3 OR read_at IS NULL) ORDER BY id"
        );
        self.rows(sql, &[self.project(), &recipient, &all], rows::message)
    }

    pub(in crate::store) fn acknowledge(&self, recipient: i64, id: i64) -> Result<(), Error> {
        let sql = "UPDATE agent_message SET read_at = now() WHERE project = $1 AND recipient = $2 AND id = $3 AND read_at IS NULL";
        self.execute(sql, &[self.project(), &recipient, &id])
            .map(|_| ())
    }
}
