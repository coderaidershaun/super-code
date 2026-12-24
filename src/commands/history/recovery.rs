//! Provides dependency pauses and a downtime log, to support agents blocked on access
//! so that their supervisor can resume them without another agent to record the outage.

use std::path::Path;

use serde_json::json;

use super::routing::{caller, caller_id, refuse};
use crate::commands::stdout::print_line_to_stdout;
use crate::commands::store_options::StoreOptions;
use crate::error::Error;
use crate::store::{Recovery, Store};
use crate::vendors::Interruption;

/// Report an external blocker and pause the calling agent. The recorder stops its vendor.
#[derive(clap::Args)]
pub struct PauseOptions {
    /// Dependency that prevents further work. Never include credentials or diagnostic text.
    #[arg(value_parser = dependency, value_name = "database|access|network|unavailable|capacity")]
    reason: Interruption,
    #[command(flatten)]
    store: StoreOptions,
}

fn dependency(value: &str) -> Result<Interruption, String> {
    use Interruption::{Access, Capacity, Database, Network, Unavailable};
    match Interruption::from_stored(value) {
        Some(reason @ (Database | Access | Network | Unavailable | Capacity)) => Ok(reason),
        _ => Err("choose database, access, network, unavailable or capacity".to_owned()),
    }
}

/// # Errors
/// Refuses a missing or ended caller and a change to a recorded reason.
pub fn pause(cwd: &Path, options: &PauseOptions) -> Result<(), Error> {
    let store = options.store.open(cwd)?;
    let run =
        caller(&store)?.ok_or_else(|| refuse("only an active recorded agent can pause itself"))?;
    store.request_pause(run.run, options.reason)?;
    print_line_to_stdout(
        &json!({
            "job": run.job, "run": run.run, "reason": options.reason, "status": "pausing"
        })
        .to_string(),
    )
}

/// Print one JSON line per interruption, with the gap until the next linked turn.
#[derive(clap::Args)]
pub struct DowntimeOptions {
    /// Job number, inherited inside a job
    #[arg(env = "SUPER_CODE_JOB")]
    job: String,
    #[command(flatten)]
    store: StoreOptions,
}

pub(super) fn check_job(store: &Store, job: &str) -> Result<(), Error> {
    if let Some(id) = caller_id()?
        && store.run(Some(id))?.job.as_deref() != Some(job)
    {
        return Err(refuse("an agent can only list sessions for its own job"));
    }
    Ok(())
}

/// # Errors
/// Refuses a different job inside an agent. Propagates store and output errors.
pub fn downtime(cwd: &Path, options: &DowntimeOptions) -> Result<(), Error> {
    let store = options.store.open(cwd)?;
    check_job(&store, &options.job)?;
    store.close_abandoned_runs()?;
    let sessions = store.sessions(&options.job)?;
    let history = Recovery::from_sessions(&sessions);
    for session in &sessions {
        if let Some(pause) = history.pauses.get(&session.run) {
            let mut line = json!(pause);
            line["job"] = json!(options.job);
            line["packet"] = json!(session.packet);
            line["vendor"] = json!(session.vendor);
            print_line_to_stdout(&line.to_string())?;
        }
    }
    Ok(())
}
