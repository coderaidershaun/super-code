//! Provides what the clean-up keeps of each step — its result for the store, and the
//! record each lens writes of what it resolved and moved — to support a report that
//! tells a lens's word from what super-code checked so that labels are never taken on
//! trust.

use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::error::Error;

/// How a step ended, as the store records it.
pub(super) struct Done {
    pub(super) status: &'static str,
    pub(super) runs: Vec<i64>,
    pub(super) commit: Option<String>,
    pub(super) detail: String,
}

impl Done {
    pub(super) fn new(status: &'static str, runs: &[i64], detail: String) -> Done {
        Done {
            status,
            runs: runs.to_vec(),
            commit: None,
            detail,
        }
    }
}

/// Removes a file an earlier, interrupted try may have left.
///
/// # Errors
/// [`Error::Io`] for a failure other than a missing file.
pub(super) fn remove_old(path: &Path) -> Result<(), Error> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(Error::Io {
            path: path.to_path_buf(),
            source: error,
        }),
        _ => Ok(()),
    }
}

/// # Errors
/// Why the file cannot be read as JSON, in a few words.
pub(super) fn read_json(path: &Path) -> Result<Value, String> {
    let text = fs::read_to_string(path).map_err(|_| format!("{} is missing", path.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("{} is not JSON: {error}", path.display()))
}

/// What a lens says it did, from its record file.
#[derive(Debug, Default)]
pub(super) struct Record {
    /// Each problem it resolved, `file:line what`; `None` when it wrote no record.
    pub(super) resolved: Option<Vec<String>>,
    /// Each move, split, merge or rename, as (from, to).
    pub(super) moves: Vec<(String, String)>,
    /// The architecture lens's answer, `yes` or `no`, and its reasons.
    pub(super) answer: Option<String>,
    pub(super) reasons: Vec<String>,
    /// Each finding the audit's fixer left, as (finding id, reason).
    pub(super) left: Vec<(String, String)>,
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// The record at `path`; an empty one when it is missing or unreadable.
pub(super) fn read_record(path: &Path) -> Record {
    let Ok(value) = read_json(path) else {
        return Record::default();
    };
    let moves = value["moves"]
        .as_array()
        .map(|moves| {
            moves
                .iter()
                .filter_map(|item| {
                    let from = item["from"].as_str()?;
                    let to = item["to"].as_str()?;
                    Some((from.to_owned(), to.to_owned()))
                })
                .collect()
        })
        .unwrap_or_default();
    let left = value["left"]
        .as_array()
        .map(|left| {
            left.iter()
                .filter_map(|item| {
                    let finding = item["finding"].as_str()?;
                    let reason = item["reason"].as_str().unwrap_or("no reason given");
                    Some((finding.trim().to_owned(), reason.trim().to_owned()))
                })
                .collect()
        })
        .unwrap_or_default();
    Record {
        left,
        resolved: value.get("resolved").map(strings),
        moves,
        answer: value["answer"].as_str().map(str::to_owned),
        reasons: strings(&value["reasons"]),
    }
}

impl Record {
    /// The resolved count, marked as the lens's word.
    pub(super) fn resolved_text(&self) -> String {
        match &self.resolved {
            Some(resolved) => format!("resolved {} (its word)", resolved.len()),
            None => "resolved: not recorded".to_owned(),
        }
    }
}
