//! Provides the writes a run makes to its row while it goes, to support a live
//! view so that tokens and opened skills show before the run ends.

use rusqlite::params;

use super::{Store, stored_count};
use crate::error::Error;
use crate::vendors::event::Usage;

impl Store {
    /// Notes the tokens summed so far from the vendor's report of each model
    /// call. A run that has ended keeps the counts it ended with.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn note_turns(&self, run: i64, usage: &Usage) -> Result<(), Error> {
        let noted = self.connection.execute(
            "UPDATE run SET tokens_input = ?2, tokens_output = ?3, tokens_cache_read = ?4, \
             tokens_cache_write = ?5, tokens_reasoning = ?6, tokens_from = 'turns' \
             WHERE id = ?1 AND status = 'running'",
            params![
                run,
                stored_count(usage.input_tokens),
                stored_count(usage.output_tokens),
                stored_count(usage.cache_read_tokens),
                stored_count(usage.cache_write_tokens),
                stored_count(usage.reasoning_tokens),
            ],
        );
        noted.map(|_| ()).map_err(|source| self.failure(source))
    }

    /// Notes every skill file a tool call of the agent has named so far, as
    /// `<skill>/<file>`.
    ///
    /// # Errors
    /// [`Error::Store`] if SQLite fails.
    pub fn note_skills_read(&self, run: i64, files: &[String]) -> Result<(), Error> {
        let files = serde_json::Value::from(files).to_string();
        let noted = self.connection.execute(
            "UPDATE run SET skills_read = ?2 WHERE id = ?1",
            params![run, files],
        );
        noted.map(|_| ()).map_err(|source| self.failure(source))
    }
}
