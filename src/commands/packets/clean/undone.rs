//! Provides the section of a job's final message that lists everything not done, to
//! support a pipeline that asks the person nothing so that each flaw left, each check
//! not met and each step that did not happen is still seen, first, at the end.

use std::path::Path;

use super::super::packets_of;
use super::Cleanup;
use super::audit;
use super::lens::record_path;
use super::record::read_record;
use crate::error::Error;
use crate::packets::git;
use crate::packets::{VALIDATION_FILE, read_validation};
use crate::store::Store;

/// Steps whose work was not kept.
const NOT_KEPT: [&str; 3] = ["discarded", "labelled", "failed"];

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

/// Each finding of the audit that is not fixed, with the fixer's reason or
/// why no fix was kept.
fn findings(cleanup: &Cleanup<'_>, steps: &[crate::store::CleanStep]) -> Vec<String> {
    let findings = audit::listed(cleanup);
    if findings.is_empty() {
        return Vec::new();
    }
    let fix = steps.iter().find(|step| step.step == "audit-fix");
    let record = read_record(&record_path(cleanup, "audit-fix"));
    let resolved: Vec<String> = record
        .resolved
        .unwrap_or_default()
        .iter()
        .filter_map(|line| line.split_whitespace().next().map(str::to_owned))
        .collect();
    let mut items = Vec::new();
    for (at, finding) in findings.iter().enumerate() {
        let id = format!("F{}", at + 1);
        let reason = match fix {
            None => "no fix ran".to_owned(),
            Some(step) if NOT_KEPT.contains(&step.status.as_str()) => {
                format!("the fix was not kept: {}", first_line(&step.detail))
            }
            Some(_) => match record.left.iter().find(|(left, _)| *left == id) {
                Some((_, reason)) => format!("left by the fixer: {reason}"),
                None if resolved.contains(&id) => continue,
                None => "the fixer neither fixed it nor said why".to_owned(),
            },
        };
        items.push(format!(
            "Flaw not fixed: {id} {}. Reason: {reason}",
            finding.trim_end_matches('.')
        ));
    }
    items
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

/// What the tests lens's kept work left undone, from its report lines: each
/// test it left though it should go, coverage it could not measure, and
/// breaks past the cap.
fn tests_left(detail: &str) -> Vec<String> {
    let said = [
        (
            "left, though it should go (its word): ",
            "The tests lens left a test that should go (its word): ",
        ),
        (
            "coverage not measured: ",
            "The tests lens's coverage was not measured: ",
        ),
        (
            "breaks not run, past clean.tests.breaks_max: ",
            "Breaks of the tests lens not run, past clean.tests.breaks_max: ",
        ),
    ];
    detail
        .lines()
        .map(str::trim_start)
        .filter_map(|line| {
            said.iter().find_map(|(found, item)| {
                line.strip_prefix(found).map(|rest| format!("{item}{rest}"))
            })
        })
        .collect()
}

/// The section, ending in a blank line: a count and one line per thing not
/// done, or one line that says nothing was left.
///
/// # Errors
/// The errors of the store.
pub(super) fn section(cleanup: &Cleanup<'_>) -> Result<String, Error> {
    let steps = cleanup.store.clean_steps(&cleanup.place.job)?;
    let mut items = negotiables(cleanup)?;
    for step in &steps {
        let not_kept = NOT_KEPT.contains(&step.status.as_str());
        match step.step.as_str() {
            "audit" if step.status == "failed" => {
                items.push(format!(
                    "The audit did not finish: {}",
                    first_line(&step.detail)
                ));
            }
            "audit" | "audit-fix" => {}
            "push" if step.status == "not_pushed" => {
                items.push(first_line(&step.detail).to_owned())
            }
            "apply" if step.status != "applied" => items.push(first_line(&step.detail).to_owned()),
            "push" | "apply" => {}
            "tests" if !not_kept => items.extend(tests_left(&step.detail)),
            lens if not_kept => items.push(format!(
                "The {lens} clean-up's work was not kept: {}",
                first_line(&step.detail)
            )),
            _ => {}
        }
    }
    items.extend(findings(cleanup, &steps));
    items.extend(labels(cleanup));
    if items.is_empty() {
        return Ok(
            "Not done: nothing. Every check is met, every flaw found was fixed, and every step finished.\n\n"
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
