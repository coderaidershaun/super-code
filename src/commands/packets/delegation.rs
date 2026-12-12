//! Provides an audit of vendor-reported delegation, to support CLI-only work
//! so that native subagent calls in any stage of the job reach the lead.

use serde_json::Value;

use super::super::run::ORCHESTRATION;
use crate::error::Error;
use crate::store::Store;
use crate::vendors::VendorName;

/// The build report covers packet runs. Once cleanup has finished, the
/// second pass covers every other job run including decisions and reviews.
pub(super) fn report(store: &Store, job: &str, packets: bool) -> Result<String, Error> {
    let mut seen = Vec::new();
    let mut unknown = Vec::new();
    for run in store.sessions(job)? {
        if run.packet.is_some() != packets {
            continue;
        }
        let names = VendorName::from_stored(&run.vendor)
            .map(|vendor| vendor.vendor().facts().subagent_tools)
            .unwrap_or_default();
        if names.is_empty() {
            if !unknown.contains(&run.vendor) {
                unknown.push(run.vendor);
            }
            continue;
        }
        let mut used = 0;
        for (_, body) in store.events_after(run.run, 0)? {
            let event: Value = serde_json::from_str(&body).unwrap_or_default();
            let name = event["name"].as_str().unwrap_or_default();
            if event["type"] == "tool_call" && names.contains(&name) {
                used += 1;
            }
        }
        if used > 0 {
            let role = match run.purpose.as_str() {
                ORCHESTRATION => "orchestrator",
                purpose => purpose,
            };
            let times = if used == 1 {
                "once".to_owned()
            } else {
                format!("{used} times")
            };
            let area = run.packet.as_deref().unwrap_or("job");
            seen.push(format!(
                "run {} ({area} {role}) used its own sub-agent tool {times}",
                run.run
            ));
        }
    }
    if !packets && seen.is_empty() && unknown.is_empty() {
        return Ok(String::new());
    }
    let mut text = if packets {
        "Outside super-code: ".to_owned()
    } else {
        "Outside super-code in other stages: ".to_owned()
    };
    if seen.is_empty() {
        text.push_str("none seen.");
    } else {
        text.push_str(&seen.join("; "));
        text.push('.');
    }
    if !unknown.is_empty() {
        text.push_str(&format!(" ({} runs: cannot tell.)", unknown.join(", ")));
    }
    text.push('\n');
    Ok(text)
}
