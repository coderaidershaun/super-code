//! Provides the audit of the cleaned-up result, a read-only agent whose findings must
//! each name a file and line that exist, to support a last review in a fresh context so
//! that the report holds only findings a reader can check.

use std::fs;

use super::record::{Done, read_json, remove_old};
use super::runs::{Turn, run_agent};
use super::{Cleanup, prompts};
use crate::error::Error;
use crate::packets::git::{self, GitError};
use crate::packets::scope;

/// The file the audit writes its findings to.
pub(super) const FINDINGS_FILE: &str = "audit.json";

/// Discards any edit of the audit, which may not edit, and says what it was.
fn discard_edits(cleanup: &Cleanup<'_>) -> Result<Option<String>, Error> {
    let failed = |error: GitError| super::super::merge::worktree_failed(cleanup.store, &error);
    let change = scope::stage_lens_change(&cleanup.tree, &[], &|_| false).map_err(failed)?;
    git::discard(&cleanup.tree).map_err(failed)?;
    if change.is_empty() {
        return Ok(None);
    }
    let files: Vec<&str> = change.files.iter().map(|(_, path)| path.as_str()).collect();
    Ok(Some(format!(
        "it edited {}, which it may not; the edits are discarded",
        files.join(", ")
    )))
}

/// The audit's findings that name a file and line of the tree: each as
/// `(blocking, "file:line claim")`, and how many were dropped.
///
/// # Errors
/// Why the findings file cannot be read.
pub(super) fn findings(cleanup: &Cleanup<'_>) -> Result<(Vec<(bool, String)>, usize), String> {
    let value = read_json(&cleanup.folder.join(FINDINGS_FILE))?;
    let Some(listed) = value["findings"].as_array() else {
        return Err("it has no `findings` list".to_owned());
    };
    let mut kept = Vec::new();
    for finding in listed {
        let file = finding["file"].as_str().unwrap_or_default();
        let line = finding["line"].as_u64().unwrap_or(0);
        let claim = finding["claim"].as_str().unwrap_or_default().trim();
        let lines =
            fs::read_to_string(cleanup.tree.join(file)).map_or(0, |text| text.lines().count());
        let exists =
            !file.is_empty() && line >= 1 && usize::try_from(line).is_ok_and(|line| line <= lines);
        if exists && !claim.is_empty() {
            let blocking = finding["severity"].as_str() == Some("blocking");
            kept.push((blocking, format!("{file}:{line} {claim}")));
        }
    }
    let dropped = listed.len() - kept.len();
    Ok((kept, dropped))
}

/// Every finding kept, `blocking file:line claim` or `note ...`, in the order
/// the fixer numbers them F1, F2 and so on; none when the audit gave no answer.
pub(super) fn listed(cleanup: &Cleanup<'_>) -> Vec<String> {
    findings(cleanup)
        .map(|(kept, _)| {
            kept.into_iter()
                .map(|(blocking, finding)| {
                    let kind = if blocking { "blocking" } else { "note" };
                    format!("{kind} {finding}")
                })
                .collect()
        })
        .unwrap_or_default()
}

fn detail(cleanup: &Cleanup<'_>) -> Result<String, String> {
    let (kept, dropped) = findings(cleanup)?;
    let blocking = kept.iter().filter(|(blocking, _)| *blocking).count();
    let mut detail = format!("{} finding(s), {blocking} blocking", kept.len());
    if dropped > 0 {
        detail.push_str(&format!(
            "; {dropped} dropped for want of a file and line that exist"
        ));
    }
    for (is_blocking, finding) in &kept {
        let kind = if *is_blocking { "blocking" } else { "note" };
        detail.push_str(&format!("\n  {kind} {finding}"));
    }
    Ok(detail)
}

/// The audit: findings with evidence, recorded for the report. An answer that
/// cannot be read gets one resume.
///
/// # Errors
/// The halts of a run that cannot start, and of git.
pub(super) fn audit(cleanup: &Cleanup<'_>, purpose: &str) -> Result<Done, Error> {
    let path = cleanup.folder.join(FINDINGS_FILE);
    remove_old(&path)?;
    let failed = |error: GitError| super::super::merge::worktree_failed(cleanup.store, &error);
    git::discard(&cleanup.tree).map_err(failed)?;
    let prompt = prompts::audit(cleanup, &path);
    let mut ran = run_agent(cleanup, "audit", Turn::New(purpose), &prompt)?;
    let mut runs = vec![ran.run];
    let mut notes = Vec::new();
    let mut retried = false;
    loop {
        notes.extend(discard_edits(cleanup)?);
        if !ran.completed {
            let detail = format!("its run ended {}", ran.status);
            return Ok(Done::new("failed", &runs, detail));
        }
        let problem = match detail(cleanup) {
            Ok(mut detail) => {
                for note in &notes {
                    detail.push_str(&format!("\n  Note: {note}."));
                }
                return Ok(Done::new("audited", &runs, detail));
            }
            Err(problem) => problem,
        };
        if retried {
            return Ok(Done::new("failed", &runs, format!("no answer: {problem}")));
        }
        retried = true;
        let text = format!(
            "super-code cannot read your answer: {problem}. Write it to {} as the first prompt says.",
            path.display()
        );
        ran = run_agent(cleanup, "audit-retry", Turn::Resume(ran.run), &text)?;
        runs.push(ran.run);
    }
}
