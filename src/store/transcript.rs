//! Provides one terminal record, to support interrupted writes so that
//! a finished run always has the corresponding result in its transcript.

use super::{Backend, Store, rows::Row};
use crate::error::Error;
use crate::vendors::Interruption;
use crate::vendors::event::{Event, Outcome, Status, Usage};
use std::time::Duration;

impl Store {
    /// Closes a run and appends its final event in the same transaction.
    ///
    /// # Errors
    /// Refuses a nonterminal status and returns the storage error if either write fails.
    pub fn finish_run(
        &self,
        run: i64,
        status: Status,
        exit_code: Option<i32>,
        duration: Duration,
        outcome: &Outcome,
    ) -> Result<(), Error> {
        self.finish_and_encode(RunEnd {
            run,
            status,
            exit_code,
            duration,
            outcome,
        })
        .map(|_| ())
    }

    /// Print the very same bytes stored for a later `show --events`.
    pub(crate) fn finish_and_encode(&self, end: RunEnd<'_>) -> Result<(Status, String), Error> {
        if end.status == Status::Running {
            return Err(Error::CheckRefused {
                reason: format!("cannot finish run {} with status running", end.run),
            });
        }
        match &self.backend {
            Backend::Sqlite(db) => db.finish_run(&end),
            Backend::Postgres(db) => db.finish_run(&end),
        }?
        .ok_or_else(|| Error::CheckRefused {
            reason: format!("run {} has no terminal record", end.run),
        })
    }
}

#[derive(Debug)]
pub(crate) struct RunEnd<'a> {
    pub(crate) run: i64,
    pub(crate) status: Status,
    pub(crate) exit_code: Option<i32>,
    pub(crate) duration: Duration,
    pub(crate) outcome: &'a Outcome,
}

#[derive(Debug)]
pub(super) struct Terminal {
    pub(super) status: Status,
    pub(super) interruption: Option<Interruption>,
}

impl RunEnd<'_> {
    /// Resolve the result under the closing write lock. A pause can arrive
    /// between the recorder's last poll and the end of the vendor process.
    pub(super) fn resolve(&self, requested: Option<&str>, master_stopped: bool) -> Terminal {
        let pause = if master_stopped {
            Some(Interruption::Stopped)
        } else {
            requested.and_then(Interruption::from_stored)
        };
        Terminal {
            status: if pause.is_some() {
                Status::Killed
            } else {
                self.status
            },
            interruption: pause.or(self.outcome.interruption),
        }
    }
}

pub(super) const RESULT_COLUMNS: &str = "id, duration_ms, exit_code, session_id, model_reported, final_message, \
    tokens_input, tokens_output, tokens_cache_read, tokens_cache_write, tokens_reasoning, cost_usd";

impl Terminal {
    /// The final report can omit a session or part of a tally. Encode the
    /// row returned by the closing write so all readers see the same values.
    pub(super) fn encode<R: Row>(&self, row: &R) -> Result<String, R::Error> {
        let count = |name| {
            row.column::<Option<i64>>(name)
                .map(|n| n.and_then(|n| u64::try_from(n).ok()))
        };
        let event = Event::Result {
            run: row.column("id")?,
            status: self.status,
            interruption: self.interruption,
            exit_code: row.column("exit_code")?,
            session_id: row.column("session_id")?,
            model: row.column("model_reported")?,
            final_message: row.column("final_message")?,
            usage: Usage {
                input_tokens: count("tokens_input")?,
                output_tokens: count("tokens_output")?,
                cache_read_tokens: count("tokens_cache_read")?,
                cache_write_tokens: count("tokens_cache_write")?,
                reasoning_tokens: count("tokens_reasoning")?,
            },
            cost_usd: row.column("cost_usd")?,
            duration_ms: count("duration_ms")?.unwrap_or_default(),
        };
        Ok(serde_json::json!(event).to_string())
    }
}

/// Keeping even one count from the running tally makes the result an estimate.
/// Both drivers bind the source immediately after the five counts.
pub(super) fn tally_update(prefix: char, first: usize) -> String {
    let columns = [
        "tokens_input",
        "tokens_output",
        "tokens_cache_read",
        "tokens_cache_write",
        "tokens_reasoning",
    ];
    let mut updates = Vec::new();
    let mut retained = Vec::new();
    for (offset, name) in columns.iter().enumerate() {
        let value = format!("{prefix}{}", first + offset);
        updates.push(format!("{name} = COALESCE({value}, {name})"));
        retained.push(format!("({value} IS NULL AND {name} IS NOT NULL)"));
    }
    let source = first + columns.len();
    updates.push(format!(
        "tokens_from = CASE WHEN {} THEN 'turns' ELSE COALESCE({prefix}{source}, tokens_from) END",
        retained.join(" OR ")
    ));
    updates.join(", ")
}

/// A lost commit reply must return the original decision on replay.
pub(super) fn recorded<R: Row>(row: &R) -> Result<Option<(Status, String)>, R::Error> {
    let status = match row.column::<String>("status")?.as_str() {
        "completed" => Status::Completed,
        "failed" => Status::Failed,
        "killed" => Status::Killed,
        _ => return Ok(None),
    };
    Ok(Some((status, row.column("body")?)))
}
