//! Provides `super-code show`, one recorded run with its events or raw lines, to
//! support reading results so that an agent learns a run's outcome without watching it.

use std::path::Path;

use crate::commands::fields::summary_line;
use crate::commands::fields::{field, list_or_dash, optional_field};
use crate::commands::stdout::{print_line_to_stdout, print_to_stdout};
use crate::commands::store_options::StoreOptions;
use serde_json::Value;

use crate::error::Error;
use crate::store::RunRecord;

/// Show one recorded run: its record, or with a flag its events or raw lines.
#[derive(clap::Args)]
#[command(
    after_help = "With no flag: `key=value` lines, the summary and final message \
                        first; `-` stands for a value the vendor did not give.\n\
                        A run still `running` whose `super-code run` process is gone shows \
                        as `killed`."
)]
pub struct ShowOptions {
    /// The run's number, as `super-code watch` shows it [default: the newest run]
    run: Option<i64>,

    /// Print the run's normalised events instead, one JSON object per line
    #[arg(long, conflicts_with_all = ["raw", "json"])]
    events: bool,

    /// Print every line the vendor wrote instead, one JSON object per line
    #[arg(long, conflicts_with = "json")]
    raw: bool,

    /// Print the record as one JSON object
    #[arg(long)]
    json: bool,

    #[command(flatten)]
    store: StoreOptions,
}

/// # Errors
/// [`Error::RunNotFound`] or [`Error::NoRuns`], the errors of the store, and
/// [`Error::Stdout`].
pub fn run(cwd: &Path, options: &ShowOptions) -> Result<(), Error> {
    let store = options.store.open(cwd)?;
    store.close_abandoned_runs()?;
    let run = store.run(options.run)?;

    if options.events {
        let events = store.events_after(run.run, 0)?;
        let lines: String = events.iter().map(|(_, body)| format!("{body}\n")).collect();
        return print_to_stdout(&lines);
    }
    if options.raw {
        let raw_lines = store.raw_lines(run.run)?;
        let lines: String = raw_lines
            .iter()
            .map(|line| json_line(line) + "\n")
            .collect();
        return print_to_stdout(&lines);
    }
    if options.json {
        return print_line_to_stdout(&json_line(&run));
    }
    print_to_stdout(&record_lines(&run))
}

fn json_line<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).expect("a record of strings and numbers always encodes as JSON")
}

fn record_lines(run: &RunRecord) -> String {
    let tokens = [
        optional_field("tokens_input", run.tokens_input.as_ref()),
        optional_field("tokens_output", run.tokens_output.as_ref()),
        optional_field("tokens_cache_read", run.tokens_cache_read.as_ref()),
        optional_field("tokens_cache_write", run.tokens_cache_write.as_ref()),
        optional_field("tokens_reasoning", run.tokens_reasoning.as_ref()),
        optional_field("cost_usd", run.cost_usd.as_ref()),
        optional_field("tokens_from", run.tokens_from.as_ref()),
    ];
    let ending = [
        optional_field("exit_code", run.exit_code.as_ref()),
        optional_field("ended_at", run.ended_at.as_ref()),
        optional_field("model_reported", run.model_reported.as_ref()),
        optional_field("resumed_from", run.resumed_from.as_ref()),
    ];
    // Each overridden field with the config's own value, as `model:opus`.
    let overridden = run
        .overridden
        .as_ref()
        .and_then(Value::as_object)
        .map(|fields| {
            let pairs = fields.iter().map(|(field, given)| match given.as_str() {
                Some(given) => format!("{field}:{given}"),
                None => format!("{field}:{given}"),
            });
            pairs.collect::<Vec<String>>().join(",")
        });
    let mut chosen_by = vec![
        field("config", &run.config),
        field("config_file", &run.config_file),
        optional_field("overridden", overridden.as_ref()),
        field("skills", &list_or_dash(&run.skills)),
        optional_field("skills_version", run.skills_version.as_ref()),
        field("skills_read", &list_or_dash(&run.skills_read)),
    ];
    // A decision, a mend and a resolver have a step; the rest have none.
    if let Some(step) = &run.step {
        chosen_by.push(field("step", step));
    }
    if !run.native_session_ids.is_empty() {
        chosen_by.push(field(
            "native_session_ids",
            &run.native_session_ids.join(","),
        ));
    }
    if let Some(reason) = run.interruption {
        chosen_by.push(field("interruption", reason.as_str()));
    }
    if let Some(from) = &run.skills_from {
        chosen_by.push(field("skills_from", from));
    }
    if let Some(role) = &run.role {
        chosen_by.push(field("role", role));
    }
    if let Some(why) = &run.why {
        chosen_by.push(field("why", why));
    }
    let lines = [
        summary_line(run),
        optional_field("final_message", run.final_message.as_ref()),
        ending.join(" "),
        tokens.join(" "),
        chosen_by.join(" "),
        optional_field("inexact", run.inexact.as_ref()),
        field("cwd", &run.cwd),
        field("command", &run.command.join(" ")),
        field("prompt", &run.prompt),
    ];
    lines.join("\n") + "\n"
}
