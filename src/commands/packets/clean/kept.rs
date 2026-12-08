//! Provides the checks that hold a writer running after the tests lens, the count of
//! tests and the line coverage, to support a clean-up whose later steps may change a
//! test but not remove or gut one so that the tests lens's result is not undone unseen.

use std::collections::BTreeSet;

use super::super::merge::worktree_failed;
use super::Cleanup;
use super::testing::{Before, measure, tests_of};
use crate::error::Error;
use crate::packets::coverage;
use crate::packets::git;
use crate::packets::scope::LensChange;
use crate::packets::testfiles::is_test_path;

/// How many lines a fault lists at most.
const SHOWN: usize = 20;

/// The faults of a change that removes a test, by name, from the files of
/// the job and of the change, or leaves a line a test ran before run by no
/// test; and the account of what was counted and measured.
///
/// # Errors
/// The halts of git.
pub(super) fn judge(
    cleanup: &Cleanup<'_>,
    step: &str,
    before: &Before,
    change: &LensChange,
) -> Result<(Vec<String>, String), Error> {
    let mut files: BTreeSet<String> = cleanup.change.files.iter().cloned().collect();
    files.extend(change.files.iter().map(|(_, path)| path.clone()));
    let old = tests_of(cleanup, &files, true);
    let new = tests_of(cleanup, &files, false);
    // A test moved to another file keeps its name.
    let name_of = |test: &String| test.rsplit("::").next().unwrap_or_default().to_owned();
    let names: BTreeSet<String> = new.iter().map(name_of).collect();
    let mut faults: Vec<String> = old
        .iter()
        .filter(|test| !names.contains(&name_of(test)))
        .map(|test| {
            format!(
                "removes the test {test}; this step may change a test that is wrong, never \
                 remove one (the tests lens alone removes tests, held by coverage and breaks)"
            )
        })
        .collect();
    let mut account = format!(
        "\n  tests in the files of the job and this step (counted): {} -> {}",
        old.len(),
        new.len()
    );
    if let Ok((command, was)) = &before.coverage {
        let diff = git::git(
            &cleanup.tree,
            &["diff", "--cached", "-U0", "--no-renames", "HEAD"],
        )
        .map_err(|error| worktree_failed(cleanup.store, &error))?;
        match measure(cleanup, command, &format!("{step}-after")) {
            Err(why) => faults.push(format!("after your change, {why}")),
            Ok(now) => {
                let lost = coverage::lost(was, &now, &diff);
                if !lost.is_empty() {
                    let shown: Vec<&str> = lost.iter().take(SHOWN).map(String::as_str).collect();
                    faults.push(format!(
                        "{} line(s) a test ran before are run by no test now: {}",
                        lost.len(),
                        shown.join(", ")
                    ));
                }
                let outside_tests = |file: &str| !is_test_path(file);
                let (covered, measured) = now.totals(&outside_tests);
                account.push_str(&format!(
                    "; coverage by `{command}` after it: {covered} of {measured} lines outside \
                     test files, {} run before and not after",
                    lost.len()
                ));
            }
        }
    }
    Ok((faults, account))
}
