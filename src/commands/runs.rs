//! Provides `super-code runs`, the list of recorded runs, to support watching
//! sub-agents so that an agent finds the run it wants to show, follow or resume.

use std::path::Path;

use super::fields::{field, optional_field};
use super::stdout::print_to_stdout;
use super::store_options::StoreOptions;
use crate::error::Error;
use crate::store::RunRecord;
use crate::vendors::VendorName;

/// List the recorded runs, newest first, one line each.
#[derive(clap::Args)]
#[command(
    after_help = "Each line: purpose, label, run, status (running, completed, failed, \
                        killed), vendor, model, effort, started_at, duration_ms, cost_usd, \
                        session_id.\n\
                        `super-code show <RUN>` gives one run in full."
)]
pub struct RunsOptions {
    /// Only runs of this vendor
    #[arg(long, value_enum)]
    vendor: Option<VendorName>,

    /// Only runs with this status
    #[arg(long, value_parser = ["running", "completed", "failed", "killed"])]
    status: Option<String>,

    /// The most runs to list
    #[arg(long, default_value_t = 20, value_name = "COUNT")]
    limit: u32,

    #[command(flatten)]
    store: StoreOptions,
}

/// # Errors
/// The errors of the store, and [`Error::Stdout`].
pub fn run(cwd: &Path, options: &RunsOptions) -> Result<(), Error> {
    let store = options.store.open(cwd)?;
    store.close_abandoned_runs()?;
    let vendor = options.vendor.map(VendorName::as_str);
    let runs = store.runs(vendor, options.status.as_deref(), options.limit)?;
    let lines: String = runs.iter().map(|run| summary_line(run) + "\n").collect();
    print_to_stdout(&lines)
}

/// The one-line form of a run, also the first line of `super-code show`. What
/// the agent is for comes first: it is what a reader looks for.
pub(super) fn summary_line(run: &RunRecord) -> String {
    [
        identity_fields(run),
        field("started_at", &run.started_at),
        optional_field("duration_ms", run.duration_ms.as_ref()),
        optional_field("cost_usd", run.cost_usd.as_ref()),
        optional_field("session_id", run.session_id.as_ref()),
    ]
    .join(" ")
}

/// Purpose, label, number, status and the agent that ran: the start of every
/// line that lists a run.
pub(super) fn identity_fields(run: &RunRecord) -> String {
    [
        field("purpose", &run.purpose),
        optional_field("label", run.label.as_ref()),
        field("run", &run.run.to_string()),
        field("status", &run.status),
        field("vendor", &run.vendor),
        field("model", &run.model),
        field("effort", &run.effort),
    ]
    .join(" ")
}
