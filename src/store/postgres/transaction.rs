//! Provides recovery for PostgreSQL writes without a natural key, to support
//! reconnecting after COMMIT so that one decision never counts twice.

use std::thread;
use std::time::Instant;

use postgres::{Client, Transaction};

use super::{Param, Postgres, RECONNECT_FOR, RECONNECT_PAUSE};
use crate::error::Error;

struct Pending<T> {
    xid: String,
    value: T,
    deadline: Instant,
}

impl<T> Pending<T> {
    /// A lost client may reconnect while its original backend is still
    /// committing. Only a known rollback makes it safe to run the write again.
    fn status(&self, client: &mut Client) -> Result<Option<String>, postgres::Error> {
        loop {
            let row = client.query_one("SELECT pg_xact_status($1::text::xid8)", &[&self.xid])?;
            let state: Option<String> = row.try_get(0)?;
            if state.as_deref() != Some("in progress") || Instant::now() >= self.deadline {
                return Ok(state);
            }
            thread::sleep(RECONNECT_PAUSE);
        }
    }
}

impl Postgres {
    /// Use this for append-only evidence and conditional changes where zero
    /// rows on a replay would falsely imply a competitor won. Idempotent
    /// writes and high-volume transcript lines use their own keys.
    pub(super) fn write_once<T: Copy>(
        &self,
        write: impl Fn(&mut Transaction<'_>) -> Result<T, postgres::Error>,
    ) -> Result<T, Error> {
        let mut pending: Option<Pending<T>> = None;
        self.call(|client| {
            if let Some(previous) = &pending {
                match previous.status(client)?.as_deref() {
                    Some("committed") => return Ok(Ok(previous.value)),
                    Some("aborted") => pending = None,
                    _ => return Ok(Err(Error::Database {
                        endpoint: self.endpoint().to_owned(),
                        cause: format!(
                            "could not confirm transaction {} after reconnecting. Inspect the saved state before retrying",
                            previous.xid
                        ),
                    })),
                }
            }
            let mut tx = client.transaction()?;
            let value = write(&mut tx)?;
            let xid = tx.query_one("SELECT pg_current_xact_id()::text", &[])?.try_get(0)?;
            // Until now a disconnect always rolled the transaction back.
            // Save its exact result before COMMIT can reach the server.
            pending = Some(Pending { xid, value, deadline: Instant::now() + RECONNECT_FOR });
            tx.commit()?;
            Ok(Ok(value))
        })?
    }

    pub(super) fn change(&self, sql: &str, values: &[Param<'_>]) -> Result<u64, Error> {
        self.write_once(|tx| tx.execute(sql, values))
    }
}
