//! Provides the writes a run makes to its row while it goes, to support a live
//! view so that tokens and opened skills show before the run ends.

use serde_json::Value;

use super::{Param, Postgres};
use crate::error::Error;
use crate::store::records::stored_count;
use crate::vendors::event::Usage;

impl Postgres {
    /// Notes the tokens summed so far from the vendor's report of each model
    /// call. A run that has ended keeps the counts it ended with.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn note_turns(&self, run: i64, usage: &Usage) -> Result<(), Error> {
        let sql = "UPDATE run SET tokens_input = $3, tokens_output = $4, \
                   tokens_cache_read = $5, tokens_cache_write = $6, tokens_reasoning = $7, \
                   tokens_from = 'turns' WHERE project = $1 AND id = $2 AND status = 'running'";
        let values: [Param<'_>; 7] = [
            self.project(),
            &run,
            &stored_count(usage.input_tokens),
            &stored_count(usage.output_tokens),
            &stored_count(usage.cache_read_tokens),
            &stored_count(usage.cache_write_tokens),
            &stored_count(usage.reasoning_tokens),
        ];
        self.execute(sql, &values).map(|_| ())
    }

    /// Notes every skill file a tool call of the agent has named so far, as
    /// `<skill>/<file>`.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn note_skills_read(&self, run: i64, files: &[String]) -> Result<(), Error> {
        let files = Value::from(files);
        let sql = "UPDATE run SET skills_read = $3 WHERE project = $1 AND id = $2";
        self.execute(sql, &[self.project(), &run, &files])
            .map(|_| ())
    }

    /// Marks a run that stopped at `seconds` since 1970 as killed, if it is
    /// still running.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn kill_lost_run(&self, run: i64, seconds: f64) -> Result<(), Error> {
        self.execute(
            "UPDATE run SET status = 'killed', ended_at = to_timestamp($3) \
             WHERE project = $1 AND id = $2 AND status = 'running'",
            &[self.project(), &run, &seconds],
        )
        .map(|_| ())
    }
}
