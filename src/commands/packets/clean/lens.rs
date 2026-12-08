//! Provides one step of the clean-up — a writing lens, the architecture question, or
//! the audit — each run, checked and kept or discarded by super-code, to support lenses
//! that are freehand inside their limits so that only work that keeps to its scope and
//! passes every gating check reaches the job's branch.

use std::fs;
use std::path::Path;

use serde_json::Value;

use super::runs::{Ran, Turn, run_agent};
use super::{Cleanup, prompts};
use crate::error::Error;
use crate::packets::git::{self, Committed, GitError};
use crate::packets::scope::{self, LensChange};

/// The file the architecture lens answers in, and its brief on yes.
pub(super) const ANSWER_FILE: &str = "architecture.json";
pub(super) const BRIEF_FILE: &str = "architecture-brief.md";
/// The file the audit writes its findings to.
pub(super) const FINDINGS_FILE: &str = "audit.json";

/// How a step ended, as the store records it.
pub(super) struct Done {
    pub(super) status: &'static str,
    pub(super) runs: Vec<i64>,
    pub(super) commit: Option<String>,
    pub(super) detail: String,
}

impl Done {
    fn new(status: &'static str, runs: &[i64], detail: String) -> Done {
        Done {
            status,
            runs: runs.to_vec(),
            commit: None,
            detail,
        }
    }
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}

fn message(
    cleanup: &Cleanup<'_>,
    step: &str,
    purpose: &str,
    runs: &[i64],
    change: &LensChange,
) -> String {
    let files: Vec<&str> = change.files.iter().map(|(_, path)| path.as_str()).collect();
    let runs: Vec<String> = runs.iter().map(ToString::to_string).collect();
    format!(
        "super-code clean-up of job {}: {step}\n\nLens {step}, by {purpose} (runs {}).\nFiles: {}.\nLines: +{} -{}.\n",
        cleanup.place.job,
        runs.join(", "),
        files.join(", "),
        change.added,
        change.removed
    )
}

/// Runs a writing lens: its work is committed when it keeps to the job's
/// scope and every gating check passes; on a failure it is resumed once with
/// the failure, and then discarded.
///
/// # Errors
/// The halts of a run that cannot start, of a check that cannot run, and of git.
pub(super) fn writer(
    cleanup: &Cleanup<'_>,
    step: &str,
    purpose: &str,
    prompt: &str,
) -> Result<Done, Error> {
    let tree = &cleanup.tree;
    let failed = |error: GitError| super::super::merge::worktree_failed(cleanup.store, &error);
    git::discard(tree).map_err(failed)?;
    let mut ran: Ran = run_agent(cleanup, step, Turn::New(purpose), prompt)?;
    let mut runs = vec![ran.run];
    let mut retried = false;
    loop {
        if !ran.completed {
            git::discard(tree).map_err(failed)?;
            let detail = format!("its run ended {}; nothing of it is kept", ran.status);
            return Ok(Done::new("failed", &runs, detail));
        }
        let change = scope::stage_lens_change(tree).map_err(failed)?;
        let left_out = match change.left_out.is_empty() {
            true => String::new(),
            false => format!("; new files are never kept: {}", change.left_out.join(", ")),
        };
        let after = if retried { "after one retry, " } else { "" };
        if change.is_empty() {
            git::discard(tree).map_err(failed)?;
            let detail = format!("{after}changed nothing{left_out}");
            return Ok(Done::new("unchanged", &runs, detail));
        }
        let faults = scope::faults(tree, &cleanup.change, &change).map_err(failed)?;
        if !faults.is_empty() {
            git::discard(tree).map_err(failed)?;
            let detail = format!("discarded: it {}", faults.join("; it "));
            return Ok(Done::new("discarded", &runs, detail));
        }
        let mut failures = cleanup.gate.failures(cleanup.store, tree)?;
        if failures.is_empty() {
            let text = message(cleanup, step, purpose, &runs, &change);
            match git::commit_staged(tree, &text).map_err(failed)? {
                Committed::Done { hash, rewritten } => {
                    git::discard(tree).map_err(failed)?;
                    let mut detail = format!(
                        "{after}committed {} after all {} gating checks passed: {}; +{} -{}",
                        &hash[..hash.len().min(10)],
                        cleanup.gate.count(),
                        change
                            .files
                            .iter()
                            .map(|(_, path)| path.as_str())
                            .collect::<Vec<_>>()
                            .join(", "),
                        change.added,
                        change.removed
                    );
                    if !rewritten.is_empty() {
                        detail.push_str(&format!("; a hook rewrote {}", rewritten.join(", ")));
                    }
                    detail.push_str(&left_out);
                    let mut done = Done::new("committed", &runs, detail);
                    done.commit = Some(hash);
                    return Ok(done);
                }
                Committed::Refused(said) => {
                    failures.push(format!(
                        "the repository's hooks refused the commit:\n{said}"
                    ));
                }
            }
        }
        git::tidy(tree).map_err(failed)?;
        if retried {
            git::discard(tree).map_err(failed)?;
            let detail = format!(
                "discarded: after one retry, still {}",
                first_line(&failures[0])
            );
            return Ok(Done::new("discarded", &runs, detail));
        }
        retried = true;
        let text = format!(
            "super-code ran the checks on your work, and these fail:\n\n{}\n\nFix your work so \
             that each passes, within the same limits. Your changes so far are staged.",
            failures.join("\n\n")
        );
        ran = run_agent(
            cleanup,
            &format!("{step}-retry"),
            Turn::Resume(ran.run),
            &text,
        )?;
        runs.push(ran.run);
    }
}

/// Discards any edit of a lens that may not edit, and says what it was.
fn discard_edits(cleanup: &Cleanup<'_>) -> Result<Option<String>, Error> {
    let failed = |error: GitError| super::super::merge::worktree_failed(cleanup.store, &error);
    let change = scope::stage_lens_change(&cleanup.tree).map_err(failed)?;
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

/// Runs a lens that only reads and answers in a file: `read` turns the file
/// into the step's result, or says why it cannot; one resume asks again.
fn answering(
    cleanup: &Cleanup<'_>,
    step: &str,
    purpose: &str,
    prompt: &str,
    answer: &Path,
    read: &dyn Fn() -> Result<(&'static str, String), String>,
) -> Result<Done, Error> {
    let failed = |error: GitError| super::super::merge::worktree_failed(cleanup.store, &error);
    git::discard(&cleanup.tree).map_err(failed)?;
    let mut ran = run_agent(cleanup, step, Turn::New(purpose), prompt)?;
    let mut runs = vec![ran.run];
    let mut notes = Vec::new();
    let mut retried = false;
    loop {
        notes.extend(discard_edits(cleanup)?);
        if !ran.completed {
            return Ok(Done::new(
                "failed",
                &runs,
                format!("its run ended {}", ran.status),
            ));
        }
        let problem = match read() {
            Ok((status, detail)) => {
                let mut detail = detail;
                for note in &notes {
                    detail.push_str(&format!("\n  Note: {note}."));
                }
                return Ok(Done::new(status, &runs, detail));
            }
            Err(problem) => problem,
        };
        if retried {
            return Ok(Done::new("failed", &runs, format!("no answer: {problem}")));
        }
        retried = true;
        let text = format!(
            "super-code cannot read your answer: {problem}. Write it to {} as the first prompt says.",
            answer.display()
        );
        ran = run_agent(
            cleanup,
            &format!("{step}-retry"),
            Turn::Resume(ran.run),
            &text,
        )?;
        runs.push(ran.run);
    }
}

fn remove_old(path: &Path) -> Result<(), Error> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(Error::Io {
            path: path.to_path_buf(),
            source: error,
        }),
        _ => Ok(()),
    }
}

fn read_json(path: &Path) -> Result<Value, String> {
    let text = fs::read_to_string(path).map_err(|_| format!("{} is missing", path.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("{} is not JSON: {error}", path.display()))
}

/// The architecture question: yes or no, with its reasons, and a brief on yes.
///
/// # Errors
/// The halts of a run that cannot start, and of git.
pub(super) fn architecture(cleanup: &Cleanup<'_>, purpose: &str) -> Result<Done, Error> {
    let answer = cleanup.folder.join(ANSWER_FILE);
    let brief = cleanup.folder.join(BRIEF_FILE);
    // An answer of an earlier, interrupted try is not this run's answer.
    remove_old(&answer)?;
    remove_old(&brief)?;
    let read = || {
        let value = read_json(&answer)?;
        let reasons: Vec<&str> = value["reasons"]
            .as_array()
            .map(|reasons| reasons.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        if reasons.is_empty() {
            return Err("it gives no reasons".to_owned());
        }
        let reasons = reasons.join(" ");
        match value["answer"].as_str() {
            Some("no") => Ok(("answered", format!("no. {reasons}"))),
            Some("yes") if fs::metadata(&brief).is_ok_and(|meta| meta.len() > 0) => Ok((
                "answered",
                format!(
                    "yes. {reasons}\n  The design brief is {}. It is new work: start it as a new \
                     `/super-code` job with that brief.",
                    brief.display()
                ),
            )),
            Some("yes") => Err(format!(
                "the answer is yes, but {} is missing",
                brief.display()
            )),
            _ => Err("`answer` is neither \"yes\" nor \"no\"".to_owned()),
        }
    };
    let prompt = prompts::architecture(cleanup, &answer, &brief);
    answering(cleanup, "architecture", purpose, &prompt, &answer, &read)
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

/// The audit: findings with evidence, recorded for the report.
///
/// # Errors
/// The halts of a run that cannot start, and of git.
pub(super) fn audit(cleanup: &Cleanup<'_>, purpose: &str) -> Result<Done, Error> {
    let path = cleanup.folder.join(FINDINGS_FILE);
    remove_old(&path)?;
    let read = || {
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
        Ok(("audited", detail))
    };
    let prompt = prompts::audit(cleanup, &path);
    answering(cleanup, "audit", purpose, &prompt, &path, &read)
}
