//! Provides validation evidence for Watch, to support accurate reporting so that
//! a changed file or incomplete review cannot imply that a check passed.

use std::path::Path;

use crate::packets::{sha256, validation::Validation};
use crate::store::RunRecord;

pub(super) fn read(path: &Path, hash: Option<&str>) -> Result<Validation, &'static str> {
    let bytes = std::fs::read(path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => "missing",
        _ => "unreadable",
    })?;
    if hash.is_some_and(|expected| sha256(&bytes) != expected) {
        return Err("changed");
    }
    serde_yaml_ng::from_slice(&bytes).map_err(|_| "invalid")
}

pub(super) fn review(run: &RunRecord) -> String {
    let show = format!("super-code show {}", run.run);
    if run.status == "running" {
        return "Waiting for the reviewer".into();
    }
    if run.status != "completed" || run.interruption.is_some() {
        return format!("No verdict · {show}");
    }
    let raw = run.final_message.as_deref().unwrap_or_default();
    // Both stores return at most 400 characters. A complete object at the
    // cutoff could still be followed by text that invalidates the response.
    if raw.chars().count() >= 400 {
        return format!("Review preview incomplete · {show}");
    }
    match crate::commands::decision::review_verdict(raw) {
        Ok((approve, reason)) => {
            let verdict = if approve { "Approve" } else { "Reject" };
            format!("{verdict} · {reason}")
        }
        Err(reason) => format!("{reason} · {show}"),
    }
}
