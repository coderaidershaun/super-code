//! Provides the section of a job's final message that lists everything not done, to
//! support a pipeline that asks the person nothing so that each concern not done, each
//! check not met and each step that did not happen is still seen, first, at the end.

use std::path::Path;

use super::super::packets_of;
use super::Cleanup;
use crate::commands::codebase::opening_fault;
use crate::error::Error;
use crate::packets::git;
use crate::packets::{VALIDATION_FILE, read_validation};
use crate::store::{CleanStep, Store};

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default().trim()
}

/// Each negotiable whose latest record is not a pass, with its reason.
fn negotiables(cleanup: &Cleanup<'_>) -> Result<Vec<String>, Error> {
    let store: &Store = cleanup.store;
    let mut items = Vec::new();
    for packet in packets_of(cleanup.place, store)? {
        let Ok(validation) = read_validation(&Path::new(&packet.dir).join(VALIDATION_FILE)) else {
            continue;
        };
        let records = store.checks(&packet.job, &packet.id)?;
        for check in &validation.negotiable {
            let latest = records
                .iter()
                .rev()
                .find(|record| record.check_id == check.id);
            let reason = match latest {
                Some(record) if record.result == "pass" => continue,
                Some(record) => first_line(&record.evidence).to_owned(),
                None => "no record".to_owned(),
            };
            items.push(format!(
                "Negotiable not met: {} {} {}. Reason: {reason}",
                packet.id,
                check.id,
                check
                    .check
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .trim_end_matches('.')
            ));
        }
    }
    Ok(items)
}

/// Each concern with no outcome or not done, then each change discarded for
/// a concern that did not end done.
fn concerns(cleanup: &Cleanup<'_>, steps: &[CleanStep]) -> Vec<String> {
    let outcome = |title: &str| {
        steps
            .iter()
            .find(|step| step.step == format!("concern:{title}"))
    };
    let mut items = Vec::new();
    for concern in &cleanup.settings.concerns {
        let title = &concern.title;
        match outcome(title) {
            None => items.push(format!(
                "Concern not done: {title}. Reason: no outcome recorded"
            )),
            Some(step) if step.status == "not-done" => items.push(format!(
                "Concern not done: {title}. Reason: {}",
                first_line(&step.detail)
            )),
            Some(_) => {}
        }
    }
    for step in steps {
        let concern = step.purpose.as_deref().unwrap_or_default();
        let ended_done = outcome(concern).is_some_and(|ended| ended.status == "done");
        if step.step.starts_with("keep-") && step.status == "discarded" && !ended_done {
            items.push(format!(
                "Change not kept ({concern}): {}",
                first_line(&step.detail)
            ));
        }
    }
    items
}

/// Each code file of the job that does not open with a short comment saying
/// what it is for, on the job's branch at the end.
fn openings(cleanup: &Cleanup<'_>) -> Vec<String> {
    cleanup
        .change
        .files
        .iter()
        .filter_map(|file| {
            opening_fault(&cleanup.tree.join(file))
                .map(|fault| format!("Opening comment missing: {file} ({fault})"))
        })
        .collect()
}

/// Each `SMELL:` label the job's result adds, as `file:line text`.
fn labels(cleanup: &Cleanup<'_>) -> Vec<String> {
    let tip = format!("super-code/{}/merged", cleanup.place.job);
    let diff = git::git(&cleanup.tree, &["diff", "-U0", &cleanup.base, &tip]).unwrap_or_default();
    let mut file = String::new();
    let mut line = 0_u64;
    let mut labels = Vec::new();
    for text in diff.lines() {
        if let Some(path) = text.strip_prefix("+++ b/") {
            file = path.to_owned();
        } else if let Some(hunk) = text.strip_prefix("@@ ") {
            let start = hunk
                .split_whitespace()
                .find_map(|part| part.strip_prefix('+'))
                .and_then(|part| part.split(',').next())
                .and_then(|number| number.parse().ok());
            line = start.unwrap_or(0);
        } else if let Some(added) = text.strip_prefix('+') {
            if added.contains("SMELL:") {
                labels.push(format!(
                    "Label left in the code (`super-code smells` lists them all): {file}:{line} {}",
                    added.trim()
                ));
            }
            line += 1;
        }
    }
    labels
}

/// What the job's own branch shows as not done: each opening comment missing
/// and each label left. Read before the branch is removed at the job's end.
pub(super) fn in_the_result(cleanup: &Cleanup<'_>) -> Vec<String> {
    let mut items = openings(cleanup);
    items.extend(labels(cleanup));
    items
}

/// The section, ending in a blank line: a count and one line per thing not
/// done, or one line that says nothing was left. `in_the_result` is what
/// [`in_the_result`] gave.
///
/// # Errors
/// The errors of the store.
pub(super) fn section(cleanup: &Cleanup<'_>, in_the_result: Vec<String>) -> Result<String, Error> {
    let steps = cleanup.store.clean_steps(&cleanup.place.job)?;
    let mut items = negotiables(cleanup)?;
    for step in &steps {
        match step.step.as_str() {
            "orchestrate" if step.status != "ended" => items.push(format!(
                "The clean-up orchestrator did not finish: {}",
                first_line(&step.detail)
            )),
            "stopped" => items.push(first_line(&step.detail).to_owned()),
            "push" if step.status == "not_pushed" => {
                items.push(first_line(&step.detail).to_owned());
            }
            "apply" if step.status != "applied" => items.push(first_line(&step.detail).to_owned()),
            _ => {}
        }
    }
    items.extend(concerns(cleanup, &steps));
    items.extend(in_the_result);
    if items.is_empty() {
        return Ok(
            "Not done: nothing. Every check is met, every concern is done, and every step finished.\n\n"
                .to_owned(),
        );
    }
    let mut text = format!(
        "NOT DONE: {} thing(s) were left undone. Read these first.\n",
        items.len()
    );
    for item in items {
        text.push_str(&format!("  - {item}\n"));
    }
    text.push('\n');
    Ok(text)
}
