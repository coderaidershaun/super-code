//! Provides policy and orchestration settings, to support review so that the lead can trace
//! each packet's chosen pattern.

use std::path::Path;

use serde_json::{Value, json};

use super::config::orchestration_of;
use crate::config::orchestration::Table;
use crate::config::policy;
use crate::error::Error;
use crate::halt;
use crate::store::{PacketField, PacketRecord, Store};

/// The table, or the halt that a faulty table or a faulty policy raises:
/// every orchestrator works by both, so neither starts work while it is wrong.
///
/// # Errors
/// The halts `config-orchestration-invalid` and `policy-invalid`.
pub(in crate::commands) fn checked_table(project: &Path, store: &Store) -> Result<Table, Error> {
    // A table that cannot be read at all is the same fault as one read with faults.
    let (table, table_faults) = orchestration_of(project)
        .map_err(|error| halt::raise(store, "config-orchestration-invalid", &error.to_string()))?;
    let policy_faults = policy::faults(&policy::text(project));
    let code = match (table_faults.is_empty(), policy_faults.is_empty()) {
        (true, true) => return Ok(table),
        (false, _) => "config-orchestration-invalid",
        (true, false) => "policy-invalid",
    };
    let named = |file: &str, faults: &[String]| {
        (!faults.is_empty()).then(|| format!("{file}: {}", faults.join("; ")))
    };
    let message: Vec<String> = [
        named("config-orchestration.yaml", &table_faults),
        named(policy::FILE, &policy_faults),
    ]
    .into_iter()
    .flatten()
    .collect();
    Err(halt::raise(store, code, &message.join(". ")))
}

/// The most characters of an agent's reason: one line beside a recorded fact.
pub(in crate::commands) const REASON_MAX: usize = 160;

/// `reason` trimmed, or why it is refused: empty, more than one line, or longer
/// than [`REASON_MAX`].
///
/// # Errors
/// The refusal, as a sentence.
pub(in crate::commands) fn short_reason(reason: &str) -> Result<String, String> {
    let reason = reason.trim();
    let length = reason.chars().count();
    if reason.is_empty() || reason.contains(['\n', '\r']) {
        return Err("give the reason in one line".to_owned());
    }
    if length > REASON_MAX {
        return Err(format!(
            "the reason has {length} characters; at most {REASON_MAX}, in one line"
        ));
    }
    Ok(reason.to_owned())
}

/// A pattern as the orchestrator chose it.
pub(in crate::commands) struct Chosen<'a> {
    pub(in crate::commands) pattern: &'a str,
    pub(in crate::commands) adds: &'a [String],
    /// The step of the policy's `## Choose` that settled it, and that step's first line.
    pub(in crate::commands) step: u32,
    pub(in crate::commands) step_text: &'a str,
    pub(in crate::commands) reason: &'a str,
}

/// Records the pattern the orchestrator chose, with its additions, step, why
/// and when; a pattern recorded before it is kept in the history.
///
/// # Errors
/// The errors of the store.
pub(in crate::commands) fn record_pattern(
    store: &Store,
    packet: &PacketRecord,
    chosen: &Chosen<'_>,
) -> Result<(), Error> {
    let mut record = packet.decision.clone().unwrap_or_else(|| json!({}));
    let earlier = record["pattern"].take();
    if !earlier.is_null() {
        match record["history"].as_array_mut() {
            Some(history) => history.push(earlier),
            None => record["history"] = json!([earlier]),
        }
    }
    record["pattern"] = json!({
        "pattern": chosen.pattern,
        "adds": chosen.adds,
        "step": chosen.step,
        "step_text": chosen.step_text,
        "reason": chosen.reason,
        "at": crate::store::now_utc(),
    });
    store.set_packet(
        &packet.job,
        &packet.id,
        PacketField::Decision,
        &record.to_string(),
    )
}

/// The additions of the recorded pattern.
#[must_use]
pub(in crate::commands) fn adds_of(decision: &Value) -> Vec<String> {
    decision["pattern"]["adds"]
        .as_array()
        .map(|adds| {
            adds.iter()
                .filter_map(|add| add.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// `fan-out+critic`: the pattern and each addition, short enough for a row.
#[must_use]
pub(in crate::commands) fn pattern_tag(decision: &Value) -> Option<String> {
    let mut tag = decision["pattern"]["pattern"].as_str()?.to_owned();
    for add in adds_of(decision) {
        tag.push_str(&format!("+{add}"));
    }
    Some(tag)
}

/// `fan-out+critic: <the orchestrator's reason>`.
#[must_use]
pub(in crate::commands) fn pattern_reasons(decision: &Value) -> Option<String> {
    let tag = pattern_tag(decision)?;
    let reason = decision["pattern"]["reason"].as_str().unwrap_or_default();
    Some(format!("{tag}: {reason}"))
}
