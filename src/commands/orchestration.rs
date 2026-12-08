//! Provides the checked orchestration table and each orchestrator's record of the
//! pattern it chose by the policy, to support tracking what each orchestrator decided
//! so that `watch` and the final report show it.

use std::path::Path;

use serde_json::{Value, json};

use super::config::orchestration_of;
use crate::config::orchestration::Table;
use crate::error::Error;
use crate::halt;
use crate::store::{PacketField, PacketRecord, Store};

/// The table, or the halt that a faulty table raises.
///
/// # Errors
/// The halt `config-orchestration-invalid`, and the errors of the configs.
pub(super) fn checked_table(project: &Path, store: &Store) -> Result<Table, Error> {
    let (table, faults) = orchestration_of(project)?;
    if faults.is_empty() {
        return Ok(table);
    }
    let message = format!("config-orchestration.yaml: {}", faults.join("; "));
    Err(halt::raise(store, "config-orchestration-invalid", &message))
}

/// Records the pattern the orchestrator chose, with its additions and why.
///
/// # Errors
/// The errors of the store.
pub(super) fn record_pattern(
    store: &Store,
    packet: &PacketRecord,
    pattern: &str,
    adds: &[String],
    reason: &str,
) -> Result<(), Error> {
    let mut record = packet.decision.clone().unwrap_or_else(|| json!({}));
    record["pattern"] = json!({"pattern": pattern, "adds": adds, "reason": reason});
    store.set_packet(
        &packet.job,
        &packet.id,
        PacketField::Decision,
        &record.to_string(),
    )
}

/// The additions of the recorded pattern.
#[must_use]
pub(super) fn adds_of(decision: &Value) -> Vec<String> {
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
pub(super) fn pattern_tag(decision: &Value) -> Option<String> {
    let mut tag = decision["pattern"]["pattern"].as_str()?.to_owned();
    for add in adds_of(decision) {
        tag.push_str(&format!("+{add}"));
    }
    Some(tag)
}

/// `fan-out+critic: <the orchestrator's reason>`.
#[must_use]
pub(super) fn pattern_reasons(decision: &Value) -> Option<String> {
    let tag = pattern_tag(decision)?;
    let reason = decision["pattern"]["reason"].as_str().unwrap_or_default();
    Some(format!("{tag}: {reason}"))
}
