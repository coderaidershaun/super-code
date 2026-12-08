//! Provides one writing lens of the clean-up — prune, ergonomics, architecture,
//! commenting, the small pass or the audit's fix — run, checked and kept, retried, or
//! discarded and labelled by super-code, to support lenses that resolve what they find
//! and label only what they cannot so that only work that keeps to its scope and passes
//! every gating check reaches the job's branch.

use std::fs;
use std::path::{Path, PathBuf};

use super::super::merge::project_in;
use super::Cleanup;
use super::record::{Done, Record, read_record, remove_old};
use super::runs::{Turn, run_agent};
use super::testing;
use crate::commands::codebase::{MAX_OPENING_LINES, opening_fault};
use crate::error::Error;
use crate::packets::git::{self, Committed, GitError};
use crate::packets::scope::{self, Allowance, Checked, LensChange};
use crate::packets::testfiles::is_test_path;

/// The design brief the architecture lens writes when it labels a change of
/// structure instead of making it.
pub(super) const BRIEF_FILE: &str = "architecture-brief.md";

/// One writing lens and what it may do.
pub(super) struct Lens<'a> {
    pub(super) step: &'a str,
    pub(super) purpose: &'a str,
    pub(super) prompt: String,
    /// It may rename or move the job's code and update callers outside the job.
    pub(super) moves: bool,
    /// It answers the architecture question, and may add files.
    pub(super) architecture: bool,
    /// It is the tests lens: it may add test files and add lines to test
    /// files outside the job, and coverage and its breaks hold it.
    pub(super) tests: bool,
    /// It runs after the tests lens: it may change a test but not remove one,
    /// and no line a test ran may lose its test.
    pub(super) keeps_tests: bool,
    /// Which code files must open with a short comment when it ends.
    pub(super) openings: Openings,
}

/// The files whose opening comment super-code checks after a lens.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Openings {
    None,
    /// Every file of the job's change: the commenting lens and the small pass.
    Job,
    /// The files this lens changed, so that a later lens keeps what
    /// commenting left.
    Changed,
}

/// The record file of a step.
pub(super) fn record_path(cleanup: &Cleanup<'_>, step: &str) -> PathBuf {
    cleanup.folder.join(format!("{step}.json"))
}

fn short(hash: &str) -> &str {
    &hash[..hash.len().min(10)]
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}

fn names(change: &LensChange, status: Option<char>) -> Vec<String> {
    change
        .files
        .iter()
        .filter(|(letter, _)| status.is_none_or(|status| *letter == status))
        .map(|(_, path)| path.clone())
        .collect()
}

/// A new file the architecture lens may add: in a folder of a file of the
/// job's change, or below one.
fn owned(cleanup: &Cleanup<'_>, path: &str) -> bool {
    cleanup.change.files.iter().any(|file| {
        let folder = Path::new(file)
            .parent()
            .map(|folder| folder.display().to_string());
        match folder.as_deref() {
            None | Some("") => true,
            Some(folder) => path.starts_with(&format!("{folder}/")),
        }
    })
}

fn stage(cleanup: &Cleanup<'_>, lens: &Lens<'_>, labels_only: bool) -> Result<LensChange, Error> {
    let allowed = |path: &str| match (labels_only, lens.architecture, lens.tests) {
        (false, true, _) => owned(cleanup, path),
        (false, _, true) => is_test_path(path),
        _ => false,
    };
    scope::stage_lens_change(&cleanup.tree, &cleanup.never, &allowed)
        .map_err(|error| super::super::merge::worktree_failed(cleanup.store, &error))
}

/// Runs the gate on what a commit of `change` would hold. A new file the lens
/// may not add is never committed, so it is taken out of the tree first:
/// work that needs such a file must fail here, not pass and be committed
/// without it.
fn gate_failures(cleanup: &Cleanup<'_>, change: &LensChange) -> Result<Vec<String>, Error> {
    for path in &change.refused {
        // A file that is gone already is what this wants.
        let _ = fs::remove_file(cleanup.tree.join(path));
    }
    let project = project_in(&cleanup.tree, cleanup.place, &cleanup.top);
    let mut failures = cleanup.gate.failures(cleanup.store, &project)?;
    if !failures.is_empty() && !change.refused.is_empty() {
        failures.push(format!(
            "super-code keeps no new file of this lens outside what it may add. These were \
             removed before the checks ran: {}. Your change must pass without them.",
            change.refused.join(", ")
        ));
    }
    Ok(failures)
}

/// The commit message and the report's detail of a kept change.
fn described(
    cleanup: &Cleanup<'_>,
    lens: &Lens<'_>,
    runs: &[i64],
    change: &LensChange,
    checked: &Checked,
    record: &Record,
) -> (String, String) {
    let runs: Vec<String> = runs.iter().map(ToString::to_string).collect();
    let mut facts = format!(
        "Files: {}.\nLines: +{} -{}.\n",
        names(change, None).join(", "),
        change.added,
        change.removed
    );
    let mut notes = String::new();
    if !checked.outside.is_empty() {
        let moves: Vec<String> = record
            .moves
            .iter()
            .map(|(from, to)| format!("{from} -> {to}"))
            .collect();
        facts.push_str(&format!(
            "Outside the job's diff: {} (moves: {}).\n",
            checked.outside.join(", "),
            moves.join("; ")
        ));
        notes.push_str(&format!(
            "; outside the job's diff: {}",
            checked.outside.join(", ")
        ));
    }
    let added = names(change, Some('A'));
    if !added.is_empty() {
        facts.push_str(&format!("New files: {}.\n", added.join(", ")));
        notes.push_str(&format!("; new files: {}", added.join(", ")));
    }
    if !change.left_out.is_empty() {
        notes.push_str(&format!(
            "; new files left out: {}",
            change.left_out.join(", ")
        ));
    }
    facts.push_str(&format!("Labels: {}.\n", checked.labels.len()));
    let message = format!(
        "super-code clean-up of job {}: {}\n\nLens {}, by {} (runs {}).\n{facts}",
        cleanup.place.job,
        lens.step,
        lens.step,
        lens.purpose,
        runs.join(", ")
    );
    let detail = format!(
        "{}; +{} -{}{notes}",
        names(change, None).join(", "),
        change.added,
        change.removed
    );
    (message, detail)
}

/// The resolved and labelled counts, and each label, for the report.
fn tally(record: &Record, labels: &[String]) -> String {
    let mut text = format!(
        "\n  {}; labelled {} (from the diff)",
        record.resolved_text(),
        labels.len()
    );
    for label in labels {
        text.push_str(&format!("\n    {label}"));
    }
    text
}

/// The code files of `openings` that do not open with a comment of at most
/// two lines saying what the file is for, as one problem that names them.
fn opening_faults(
    cleanup: &Cleanup<'_>,
    openings: Openings,
    change: &LensChange,
) -> Option<String> {
    let files = match openings {
        Openings::None => return None,
        Openings::Job => cleanup.change.files.clone(),
        Openings::Changed => names(change, None),
    };
    let faults: Vec<String> = files
        .iter()
        .filter_map(|file| {
            opening_fault(&cleanup.tree.join(file)).map(|fault| format!("{file} ({fault})"))
        })
        .collect();
    (!faults.is_empty()).then(|| {
        format!(
            "these code files do not open with a comment of at most {MAX_OPENING_LINES} lines \
             that says what the file is for: {}",
            faults.join(", ")
        )
    })
}

/// The architecture answer as the report's first words, or why it is not
/// usable: a yes must be made in the change, or labelled with the brief.
fn answer(
    cleanup: &Cleanup<'_>,
    record: &Record,
    change: &LensChange,
    checked: &Checked,
) -> Result<String, String> {
    let reasons = record.reasons.join(" ");
    if reasons.is_empty() {
        return Err("the record gives no reasons".to_owned());
    }
    let brief = cleanup.folder.join(BRIEF_FILE);
    let has_brief = fs::metadata(&brief).is_ok_and(|meta| meta.len() > 0);
    match record.answer.as_deref() {
        Some("no") => Ok(format!("no. {reasons}")),
        Some("yes") if has_brief => Ok(format!(
            "yes. {reasons}\n  Labelled, not made: the design brief is {}. Start it as a new \
             `/super-code` job with that brief.",
            brief.display()
        )),
        Some("yes") if change.is_empty() || checked.comments_only => Err(format!(
            "the answer is yes, but the change is not made and {} is missing",
            brief.display()
        )),
        Some("yes") => Ok(format!("yes, and made. {reasons}")),
        _ => Err("`answer` is neither \"yes\" nor \"no\"".to_owned()),
    }
}

/// Runs a writing lens: its work is committed when it keeps to its scope and
/// every gating check passes; on a problem it is resumed once with it; then
/// its work is discarded, and it is resumed once more to leave labels only.
///
/// # Errors
/// The halts of a run that cannot start, of a check that cannot run, and of git.
pub(super) fn writer(cleanup: &Cleanup<'_>, lens: &Lens<'_>) -> Result<Done, Error> {
    let tree = &cleanup.tree;
    let failed = |error: GitError| super::super::merge::worktree_failed(cleanup.store, &error);
    let record_file = record_path(cleanup, lens.step);
    remove_old(&record_file)?;
    if lens.architecture {
        remove_old(&cleanup.folder.join(BRIEF_FILE))?;
    }
    git::discard(tree).map_err(failed)?;
    let before = lens.tests.then(|| testing::before(cleanup));
    let kept_before = (lens.keeps_tests && !lens.tests)
        .then(|| testing::before_named(cleanup, &format!("{}-before", lens.step)));
    git::discard(tree).map_err(failed)?;
    let mut ran = run_agent(cleanup, lens.step, Turn::New(lens.purpose), &lens.prompt)?;
    let mut runs = vec![ran.run];
    let mut retried = false;
    loop {
        if !ran.completed {
            git::discard(tree).map_err(failed)?;
            let detail = format!("its run ended {}; nothing of it is kept", ran.status);
            return Ok(Done::new("failed", &runs, detail));
        }
        let record = read_record(&record_file);
        let after = if retried { "after one retry, " } else { "" };
        let change = stage(cleanup, lens, false)?;
        let allowance = Allowance {
            moves: &record.moves,
            outside: lens.moves,
            new_files: lens.architecture || lens.tests,
            test_additions: lens.tests,
        };
        let checked = scope::check(tree, &cleanup.change, &change, allowance).map_err(failed)?;
        let mut problems = checked.faults.clone();
        let mut said = String::new();
        if lens.architecture {
            match answer(cleanup, &record, &change, &checked) {
                Ok(text) => said = format!("{text}\n  "),
                Err(problem) => problems.push(problem),
            }
        }
        if problems.is_empty() {
            problems.extend(opening_faults(cleanup, lens.openings, &change));
        }
        if change.is_empty() && problems.is_empty() {
            git::discard(tree).map_err(failed)?;
            let left = match change.left_out.is_empty() {
                true => String::new(),
                false => format!("; new files left out: {}", change.left_out.join(", ")),
            };
            let detail = format!("{said}{after}changed nothing{left}{}", tally(&record, &[]));
            let status = if lens.architecture {
                "answered"
            } else {
                "unchanged"
            };
            return Ok(Done::new(status, &runs, detail));
        }
        if problems.is_empty() {
            problems = gate_failures(cleanup, &change)?;
        }
        let mut account = String::new();
        if let (true, Some(before)) = (problems.is_empty(), &before) {
            (problems, account) = testing::judge(cleanup, before, &change, &record_file)?;
        }
        if let (true, Some(before)) = (problems.is_empty(), &kept_before) {
            (problems, account) = super::kept::judge(cleanup, lens.step, before, &change)?;
        }
        if problems.is_empty() {
            let (message, detail) = described(cleanup, lens, &runs, &change, &checked, &record);
            match git::commit_staged(tree, &message).map_err(failed)? {
                Committed::Done { hash, rewritten } => {
                    git::discard(tree).map_err(failed)?;
                    let mut detail = format!(
                        "{said}{after}committed {} after all {} gating checks passed: {detail}",
                        short(&hash),
                        cleanup.gate.count(),
                    );
                    if !rewritten.is_empty() {
                        detail.push_str(&format!("; a hook rewrote {}", rewritten.join(", ")));
                    }
                    detail.push_str(&tally(&record, &checked.labels));
                    detail.push_str(&account);
                    let mut done = Done::new("committed", &runs, detail);
                    done.commit = Some(hash);
                    return Ok(done);
                }
                Committed::Refused(output) => problems.push(format!(
                    "the repository's hooks refused the commit:\n{output}"
                )),
            }
        }
        git::tidy(tree).map_err(failed)?;
        if retried {
            let reason = format!("after one retry, still: {}", first_line(&problems[0]));
            return label_only(cleanup, lens, runs, ran.run, &reason, &said);
        }
        retried = true;
        let text = format!(
            "super-code checked your work, and found these problems:\n\n{}\n\nFix your work so \
             that none remains, within the same limits. Your changes so far are staged.",
            problems.join("\n\n")
        );
        let name = format!("{}-retry", lens.step);
        ran = run_agent(cleanup, &name, Turn::Resume(ran.run), &text)?;
        runs.push(ran.run);
    }
}

/// After a discard: the lens is resumed once to leave a `SMELL:` label for
/// each problem it could not resolve, and nothing else. The labels are kept
/// when the change adds only comments, inside the job's files, and every
/// gating check still passes.
fn label_only(
    cleanup: &Cleanup<'_>,
    lens: &Lens<'_>,
    mut runs: Vec<i64>,
    last: i64,
    reason: &str,
    said: &str,
) -> Result<Done, Error> {
    let tree = &cleanup.tree;
    let failed = |error: GitError| super::super::merge::worktree_failed(cleanup.store, &error);
    git::discard(tree).map_err(failed)?;
    let brief = match lens.architecture {
        true => format!(
            " IF your answer is yes, THEN also write the design brief to {}.",
            cleanup.folder.join(BRIEF_FILE).display()
        ),
        false => String::new(),
    };
    let text = format!(
        "super-code discarded your change: {reason}. The files are back as they were.\n\nNow \
         only label. For each problem you found and could not resolve, add a comment \
         `SMELL: <the problem, and why it is left>` at its place, in one or two plain \
         sentences. Add comment lines only, in the job's files; change no code.{brief}"
    );
    let name = format!("{}-label", lens.step);
    let ran = run_agent(cleanup, &name, Turn::Resume(last), &text)?;
    runs.push(ran.run);
    let discarded = |why: &str| -> Result<Done, Error> {
        git::discard(tree).map_err(failed)?;
        let detail = format!("{said}discarded: {reason}; {why}");
        Ok(Done::new("discarded", &runs, detail))
    };
    if !ran.completed {
        return discarded(&format!("its label run ended {}", ran.status));
    }
    let change = stage(cleanup, lens, true)?;
    if change.is_empty() {
        return discarded("it left no label");
    }
    let checked =
        scope::check(tree, &cleanup.change, &change, Allowance::default()).map_err(failed)?;
    if !checked.comments_only || !checked.faults.is_empty() {
        return discarded("its labels changed more than comments in the job's files");
    }
    if !gate_failures(cleanup, &change)?.is_empty() {
        return discarded("a gating check fails with its labels");
    }
    let record = read_record(&record_path(cleanup, lens.step));
    let label_lens = Lens {
        step: lens.step,
        purpose: lens.purpose,
        prompt: String::new(),
        moves: false,
        architecture: false,
        tests: false,
        keeps_tests: false,
        openings: Openings::None,
    };
    let (message, _) = described(cleanup, &label_lens, &runs, &change, &checked, &record);
    match git::commit_staged(tree, &message).map_err(failed)? {
        Committed::Done { hash, .. } => {
            git::discard(tree).map_err(failed)?;
            let detail = format!(
                "{said}discarded: {reason}; then labelled in {}{}",
                short(&hash),
                tally(&record, &checked.labels)
            );
            let mut done = Done::new("labelled", &runs, detail);
            done.commit = Some(hash);
            Ok(done)
        }
        Committed::Refused(_) => discarded("the hooks refused its labels"),
    }
}
