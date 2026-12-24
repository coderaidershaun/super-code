//! Provides the accounting of tests a kept change removes — tests counted by name before
//! and after, and line coverage measured at HEAD and on the change — to support a clean-up
//! that may cut tests so that every line the tests ran is still run by one.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use super::super::merge::{project_in, worktree_failed};
use super::Cleanup;
use crate::error::Error;
use crate::packets::coverage::{self, Coverage, Paths};
use crate::packets::git;
use crate::packets::runner::{Place, run_locked, tail};
use crate::packets::scope::StagedChange;
use crate::packets::testfiles::tests_in;
use crate::packets::validation::Check;

/// The most lost lines a fault lists.
const SHOWN: usize = 20;

/// The tests in `files` of the worktree, as `path::name`, read from HEAD
/// when `at_head`, else from the files.
fn tests_of(tree: &Path, files: &BTreeSet<String>, at_head: bool) -> Vec<String> {
    let mut tests = Vec::new();
    for file in files {
        let text = match at_head {
            true => git::git(tree, &["show", &format!("HEAD:{file}")]).ok(),
            false => fs::read_to_string(tree.join(file)).ok(),
        };
        for name in tests_in(file, &text.unwrap_or_default()) {
            tests.push(format!("{file}::{name}"));
        }
    }
    tests
}

/// Runs the suite with coverage in the project inside `tree`; the coverage
/// it wrote, or why there is none.
fn measure(
    cleanup: &Cleanup<'_>,
    tree: &Path,
    command: &str,
    name: &str,
) -> Result<Coverage, String> {
    let output = cleanup.folder.join(format!("coverage-{name}.out"));
    let _ = fs::remove_file(&output);
    let check = Check {
        id: "coverage".to_owned(),
        check: String::new(),
        run: Some(command.to_owned()),
        expect: None,
        timeout_s: Some(cleanup.settings.minutes * 60),
        observe: None,
        waive_only_if: None,
    };
    let project = project_in(tree, cleanup.place, &cleanup.top);
    let env = [(
        "SUPER_CODE_COVERAGE".to_owned(),
        output.display().to_string(),
    )];
    let place = Place {
        tree: &project,
        env: &env,
    };
    let outcome = run_locked(&check, &place, &cleanup.gate.lock)
        .map_err(|error| format!("`{command}` cannot run: {error}"))?;
    if !outcome.passed {
        return Err(format!(
            "`{command}` failed: {}\n{}",
            outcome.fault.unwrap_or_default(),
            tail(outcome.output.trim(), 600)
        ));
    }
    let text = fs::read_to_string(&output)
        .map_err(|_| format!("`{command}` wrote no coverage to {}", output.display()))?;
    let mut tops = vec![tree.display().to_string()];
    if let Ok(canonical) = tree.canonicalize() {
        tops.push(canonical.display().to_string());
    }
    let inside = project
        .strip_prefix(tree)
        .map(|inside| inside.display().to_string())
        .unwrap_or_default();
    let inside = match inside.is_empty() {
        true => inside,
        false => format!("{inside}/"),
    };
    let go_mod = fs::read_to_string(project.join("go.mod")).unwrap_or_default();
    let module = go_mod
        .lines()
        .find_map(|line| line.strip_prefix("module "))
        .map(str::trim);
    let paths = Paths {
        tops: &tops,
        project: &inside,
        module,
    };
    let coverage = Coverage::parse(&text, &paths);
    match coverage.measured.is_empty() {
        true => Err(format!("`{command}` wrote a report with no lines in it")),
        false => Ok(coverage),
    }
}

/// Measures coverage on HEAD, in a worktree of its own beside the change.
fn measure_head(cleanup: &Cleanup<'_>, command: &str) -> Result<Result<Coverage, String>, Error> {
    let failed = |error| worktree_failed(cleanup.store, &error);
    let head = cleanup.folder.join("head");
    let head_text = head.display().to_string();
    let _ = git::git(
        &cleanup.tree,
        &["worktree", "remove", "--force", &head_text],
    );
    git::git(
        &cleanup.tree,
        &["worktree", "add", "-q", "--detach", &head_text, "HEAD"],
    )
    .map_err(failed)?;
    let measured = measure(cleanup, &head, command, "head");
    git::git(
        &cleanup.tree,
        &["worktree", "remove", "--force", &head_text],
    )
    .map_err(failed)?;
    Ok(measured)
}

/// The faults of a staged change that removes tests: a test a must names, or
/// a line a test ran before and no test runs now; and the account for the
/// commit message. A change that removes no test is not measured.
///
/// # Errors
/// The halts of git.
pub(super) fn account(
    cleanup: &Cleanup<'_>,
    change: &StagedChange,
) -> Result<(Vec<String>, String), Error> {
    let mut files: BTreeSet<String> = cleanup.change.files.iter().cloned().collect();
    files.extend(change.files.iter().map(|(_, path)| path.clone()));
    let old = tests_of(&cleanup.tree, &files, true);
    let new = tests_of(&cleanup.tree, &files, false);
    // A test moved to another file keeps its name.
    let name_of = |test: &String| test.rsplit("::").next().unwrap_or_default().to_owned();
    let names: BTreeSet<String> = new.iter().map(name_of).collect();
    let removed: Vec<&String> = old
        .iter()
        .filter(|test| !names.contains(&name_of(test)))
        .collect();
    let counted = format!(
        "Tests in the job's and the change's files: {} -> {}.",
        old.len(),
        new.len()
    );
    if removed.is_empty() {
        return Ok((Vec::new(), counted));
    }
    let commands = cleanup.gate.commands();
    let mut faults: Vec<String> = removed
        .iter()
        .filter(|test| {
            let name = name_of(test);
            name.len() > 3 && commands.iter().any(|command| command.contains(&name))
        })
        .map(|test| format!("removes the test {test}, which a must runs by name"))
        .collect();
    let removed_text = removed
        .iter()
        .map(|test| test.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let project = project_in(&cleanup.tree, cleanup.place, &cleanup.top);
    let rule = cleanup
        .settings
        .coverage
        .iter()
        .find(|rule| project.join(&rule.when).exists());
    let Some(rule) = rule else {
        faults.push(format!(
            "removes {removed_text}; no rule of clean.tests.coverage matches this project: add \
             `- {{ when: <a file of the project>, run: '<the suite, writing LCOV to \
             $SUPER_CODE_COVERAGE>' }}` there in config-orchestration.yaml"
        ));
        return Ok((faults, counted));
    };
    let was = match measure_head(cleanup, &rule.run)? {
        Ok(was) => was,
        Err(why) => {
            faults.push(format!("removes {removed_text}; before the change, {why}"));
            return Ok((faults, counted));
        }
    };
    let now = match measure(cleanup, &cleanup.tree, &rule.run, "change") {
        Ok(now) => now,
        Err(why) => {
            faults.push(format!("after the change, {why}"));
            return Ok((faults, counted));
        }
    };
    let diff = git::git(
        &cleanup.tree,
        &["diff", "--cached", "-U0", "--no-renames", "HEAD"],
    )
    .map_err(|error| worktree_failed(cleanup.store, &error))?;
    let lost = coverage::lost(&was, &now, &diff);
    if !lost.is_empty() {
        let shown: Vec<&str> = lost.iter().take(SHOWN).map(String::as_str).collect();
        faults.push(format!(
            "removes {removed_text}, and {} line(s) a test ran before are run by no test now: {}",
            lost.len(),
            shown.join(", ")
        ));
    }
    Ok((
        faults,
        format!(
            "{counted} Removed: {removed_text}. Coverage by `{}`: no line lost.",
            rule.run
        ),
    ))
}
