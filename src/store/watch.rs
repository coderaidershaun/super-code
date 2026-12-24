//! Provides compact records for watch, to support large projects so that the
//! monitor can count older work without loading requests or transcripts.

use super::{Backend, Store, rows::Row};
use crate::error::Error;

pub(crate) struct MasterState {
    pub(crate) id: i64,
    pub(crate) stopped: bool,
    pub(crate) job_limit: i64,
}

pub(super) fn master<R: Row>(row: &R) -> Result<MasterState, R::Error> {
    Ok(MasterState {
        id: row.column("id")?,
        stopped: row.column("stopped")?,
        job_limit: row.column("job_limit")?,
    })
}

#[derive(Debug)]
pub(crate) struct JobUsage {
    pub first: i64,
    pub started_at: String,
    pub runs: usize,
    pub counts: [Option<i64>; 5],
    pub has_tally: bool,
    pub uncounted: usize,
    pub cost_usd: Option<f64>,
    pub uncosted: usize,
}

// Postgres sums bigint as numeric. Keep both back ends on the same types,
// and keep an absent vendor count distinct from a reported zero.
pub(super) const USAGE: &str = "
    job, MIN(id) AS first_run, COUNT(*) AS runs,
    CAST(SUM(CASE WHEN tokens_input < 0 THEN 0 ELSE tokens_input END) AS BIGINT) AS input,
    CAST(SUM(CASE WHEN tokens_output < 0 THEN 0 ELSE tokens_output END) AS BIGINT) AS output,
    CAST(SUM(CASE WHEN tokens_cache_read < 0 THEN 0 ELSE tokens_cache_read END) AS BIGINT) AS cache_read,
    CAST(SUM(CASE WHEN tokens_cache_write < 0 THEN 0 ELSE tokens_cache_write END) AS BIGINT) AS cache_write,
    CAST(SUM(CASE WHEN tokens_reasoning < 0 THEN 0 ELSE tokens_reasoning END) AS BIGINT) AS reasoning,
    COUNT(*) FILTER (WHERE tokens_from = 'turns' AND COALESCE(tokens_input, tokens_output,
        tokens_cache_read, tokens_cache_write, tokens_reasoning) IS NOT NULL) AS tallies,
    COUNT(*) FILTER (WHERE status = 'running' AND COALESCE(tokens_input, tokens_output,
        tokens_cache_read, tokens_cache_write, tokens_reasoning) IS NULL) AS uncounted,
    SUM(cost_usd) AS cost_usd, COUNT(*) - COUNT(cost_usd) AS uncosted";

pub(super) fn usage<R: Row>(row: &R) -> Result<(String, JobUsage), R::Error> {
    let count = |name| {
        row.column::<i64>(name)
            .map(|n| usize::try_from(n).unwrap_or(usize::MAX))
    };
    let summary = JobUsage {
        first: row.column("first_run")?,
        started_at: row.column("started_at")?,
        runs: count("runs")?,
        counts: [
            row.column("input")?,
            row.column("output")?,
            row.column("cache_read")?,
            row.column("cache_write")?,
            row.column("reasoning")?,
        ],
        has_tally: count("tallies")? > 0,
        uncounted: count("uncounted")?,
        cost_usd: row.column("cost_usd")?,
        uncosted: count("uncosted")?,
    };
    Ok((row.column("job")?, summary))
}

impl Store {
    /// Include masters that have not yet assigned a job.
    pub(crate) fn master_states(&self) -> Result<Vec<MasterState>, Error> {
        match &self.backend {
            Backend::Sqlite(db) => db.master_states(),
            Backend::Postgres(db) => db.master_states(),
        }
    }

    /// Stop at the newest run visible in this refresh.
    pub(crate) fn job_usage(&self, newest: i64) -> Result<Vec<(String, JobUsage)>, Error> {
        match &self.backend {
            Backend::Sqlite(db) => db.job_usage(newest),
            Backend::Postgres(db) => db.job_usage(newest),
        }
    }
}
