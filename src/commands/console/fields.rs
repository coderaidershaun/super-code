//! Provides the `key=value` form of a record line, to support the commands that
//! print runs and vendors so that an agent splits every line the same way.

use crate::store::RunRecord;
use std::fmt::Display;

/// One `key=value` pair. A value that is empty or holds a space, a quote or a
/// line end is written as a JSON string, so a line always splits on spaces.
pub(in crate::commands) fn field(key: &str, value: &str) -> String {
    let is_plain = !value.is_empty()
        && !value.contains(|c: char| c.is_whitespace() || c == '"' || c.is_control());
    if is_plain {
        return format!("{key}={value}");
    }
    format!("{key}={}", serde_json::Value::from(value))
}

/// A pair whose value may be absent; `-` stands for absent.
pub(in crate::commands) fn optional_field<T: Display>(key: &str, value: Option<&T>) -> String {
    match value {
        Some(value) => field(key, &value.to_string()),
        None => format!("{key}=-"),
    }
}

/// A list as one comma-separated value; `-` stands for an empty list.
pub(in crate::commands) fn list_or_dash(items: &[String]) -> String {
    if items.is_empty() {
        return "-".to_owned();
    }
    items.join(",")
}

/// The one-line form of a run, also the first line of `super-code show`. What
/// the agent is for comes first: it is what a reader looks for.
pub(in crate::commands) fn summary_line(run: &RunRecord) -> String {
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
pub(in crate::commands) fn identity_fields(run: &RunRecord) -> String {
    identity_fields_with_status(run, &run.status)
}

pub(in crate::commands) fn identity_fields_with_status(run: &RunRecord, status: &str) -> String {
    [
        field("purpose", &run.purpose),
        optional_field("label", run.label.as_ref()),
        field("run", &run.run.to_string()),
        field("status", status),
        field("vendor", &run.vendor),
        field("model", &run.model),
        field("effort", &run.effort),
    ]
    .join(" ")
}
