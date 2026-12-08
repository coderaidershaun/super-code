//! Provides what holds the tests lens — the tests counted before and after it, line
//! coverage measured before and after it, and each break it names run against the suite
//! — to support a lens that removes tests, the one change the musts cannot judge, so that
//! its work is kept only when a program finds that what the tests caught is still caught.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::super::merge::{project_in, worktree_failed};
use super::Cleanup;
use super::record::{read_json, remove_old};
use crate::error::Error;
use crate::packets::coverage::{self, Coverage, Paths};
use crate::packets::git;
use crate::packets::runner::{Place, run_check, tail};
use crate::packets::scope::LensChange;
use crate::packets::testfiles::{is_test_path, kind, tests_in};
use crate::packets::validation::Check;

/// The most lost lines a fault lists.
const SHOWN: usize = 20;

/// One test, as `path::name`.
type Test = String;

/// What super-code measured before the tests lens ran.
pub(super) struct Before {
    /// The coverage command and what it measured, or why nothing was measured.
    pub(super) coverage: Result<(String, Coverage), String>,
}

/// What the lens says it removed, kept and left, from its record.
struct Said {
    removed: Vec<Removal>,
    kept_unit: Vec<String>,
    left: Vec<String>,
}

/// A group of removed tests and the break that proves another test catches
/// what they caught.
struct Removal {
    tests: Vec<String>,
    caught_by: String,
    file: String,
    line: usize,
    to: String,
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

fn said(record: &Path) -> Said {
    let value = read_json(record).unwrap_or_default();
    let removed = value["removed"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| Removal {
                    tests: strings(&item["tests"]),
                    caught_by: item["caught_by"].as_str().unwrap_or_default().to_owned(),
                    file: item["break"]["file"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                    line: item["break"]["line"]
                        .as_u64()
                        .and_then(|line| usize::try_from(line).ok())
                        .unwrap_or(0),
                    to: item["break"]["to"].as_str().unwrap_or_default().to_owned(),
                })
                .collect()
        })
        .unwrap_or_default();
    let kept_unit = value["kept_unit"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    let test = item["test"].as_str().unwrap_or_default();
                    let why = item["why"].as_str().unwrap_or("no reason given");
                    format!("{test}: {why}")
                })
                .collect()
        })
        .unwrap_or_default();
    Said {
        removed,
        kept_unit,
        left: strings(&value["left"]),
    }
}

/// The tests in `files`, read from HEAD when `at_head`, else from the tree.
pub(super) fn tests_of(
    cleanup: &Cleanup<'_>,
    files: &BTreeSet<String>,
    at_head: bool,
) -> Vec<Test> {
    let mut tests = Vec::new();
    for file in files {
        let text = match at_head {
            true => git::git(&cleanup.tree, &["show", &format!("HEAD:{file}")]).ok(),
            false => fs::read_to_string(cleanup.tree.join(file)).ok(),
        };
        for name in tests_in(file, &text.unwrap_or_default()) {
            tests.push(format!("{file}::{name}"));
        }
    }
    tests
}

/// The tests of the job's change, as HEAD holds them, that a gating command
/// names by their name or their file: no lens may rename or remove them.
pub(super) fn protected(cleanup: &Cleanup<'_>) -> Vec<Test> {
    let files: BTreeSet<String> = cleanup.change.files.iter().cloned().collect();
    let commands = cleanup.gate.commands();
    tests_of(cleanup, &files, true)
        .into_iter()
        .filter(|test| {
            let (file, name) = test.split_once("::").unwrap_or_default();
            commands
                .iter()
                .any(|command| (name.len() > 3 && command.contains(name)) || command.contains(file))
        })
        .collect()
}

fn project(cleanup: &Cleanup<'_>) -> PathBuf {
    project_in(&cleanup.tree, cleanup.place, &cleanup.top)
}

/// Runs the suite with coverage in the project; the coverage it wrote, or why
/// there is none.
pub(super) fn measure(
    cleanup: &Cleanup<'_>,
    command: &str,
    name: &str,
) -> Result<Coverage, String> {
    let output = cleanup.folder.join(format!("coverage-{name}.out"));
    remove_old(&output).map_err(|error| error.to_string())?;
    let check = Check {
        id: "coverage".to_owned(),
        check: String::new(),
        run: Some(command.to_owned()),
        expect: None,
        timeout_s: Some(cleanup.settings.lens_timeout_s),
        observe: None,
        waive_only_if: None,
    };
    let project = project(cleanup);
    let env = [(
        "SUPER_CODE_COVERAGE".to_owned(),
        output.display().to_string(),
    )];
    let outcome = run_check(
        &check,
        &Place {
            tree: &project,
            env: &env,
        },
    )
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
    let mut tops = vec![cleanup.tree.display().to_string()];
    if let Ok(canonical) = cleanup.tree.canonicalize() {
        tops.push(canonical.display().to_string());
    }
    let inside = project
        .strip_prefix(&cleanup.tree)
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
    let coverage = Coverage::parse(
        &text,
        &Paths {
            tops: &tops,
            project: &inside,
            module,
        },
    );
    match coverage.measured.is_empty() {
        true => Err(format!("`{command}` wrote a report with no lines in it")),
        false => Ok(coverage),
    }
}

/// Measures coverage on the tree as HEAD holds it, before the lens runs.
pub(super) fn before(cleanup: &Cleanup<'_>) -> Before {
    before_named(cleanup, "before")
}

/// As [`before`], with the coverage written under `name`.
pub(super) fn before_named(cleanup: &Cleanup<'_>, name: &str) -> Before {
    let project = project(cleanup);
    let rule = cleanup.settings.tests.as_ref().and_then(|rule| {
        rule.coverage
            .iter()
            .find(|rule| project.join(&rule.when).exists())
    });
    let coverage = match rule {
        None => Err("no rule of clean.tests.coverage matches this project".to_owned()),
        Some(rule) => measure(cleanup, &rule.run, name)
            .map(|coverage| (rule.run.clone(), coverage))
            .map_err(|why| format!("{why}\n(before the lens)")),
    };
    Before { coverage }
}

/// Applies `removal`'s break to the tree, runs the suite, and puts the line
/// back. A break must be one line of code the lens did not write, outside the
/// test files. `Ok(None)` when the suite caught it.
fn run_break(
    cleanup: &Cleanup<'_>,
    before: &Before,
    removal: &Removal,
    written: &std::collections::BTreeMap<String, BTreeSet<usize>>,
) -> Result<Option<String>, Error> {
    let place = format!("{}:{}", removal.file, removal.line);
    if removal.file.is_empty() || removal.line == 0 {
        return Ok(Some(format!(
            "the removal of {} names no break with a file and line",
            removal.tests.join(", ")
        )));
    }
    if is_test_path(&removal.file) {
        return Ok(Some(format!(
            "the break at {place} is in a test file; break the code under test"
        )));
    }
    if written
        .get(&removal.file)
        .is_some_and(|lines| lines.contains(&removal.line))
    {
        return Ok(Some(format!(
            "the break at {place} is on a line you wrote; break code the job wrote"
        )));
    }
    let path = cleanup.tree.join(&removal.file);
    let Ok(original) = fs::read_to_string(&path) else {
        return Ok(Some(format!(
            "the break names {place}, which does not exist"
        )));
    };
    let lines: Vec<&str> = original.split('\n').collect();
    let Some(from) = lines.get(removal.line - 1) else {
        return Ok(Some(format!(
            "the break names {place}, past the file's end"
        )));
    };
    if from.trim() == removal.to.trim() || from.trim().is_empty() {
        return Ok(Some(format!(
            "the break at {place} changes nothing that runs"
        )));
    }
    let mut broken = lines.clone();
    broken[removal.line - 1] = &removal.to;
    let write = |text: &str| {
        fs::write(&path, text).map_err(|source| Error::Io {
            path: path.clone(),
            source,
        })
    };
    write(&broken.join("\n"))?;
    let caught = match &before.coverage {
        Ok((command, _)) => measure(cleanup, command, "break").is_err(),
        Err(_) => !cleanup
            .gate
            .failures(cleanup.store, &project(cleanup))?
            .is_empty(),
    };
    write(&original)?;
    Ok((!caught).then(|| {
        format!(
            "the break {place} `{}` -> `{}` passes every test, so what {} caught is caught \
             no more",
            from.trim(),
            removal.to.trim(),
            removal.tests.join(", ")
        )
    }))
}

/// The lanes of `tests`, as `unit 3, fitness 1`.
fn lanes(tests: &[Test]) -> Vec<(&'static str, usize)> {
    ["integration", "contract", "fitness", "unit", "other"]
        .into_iter()
        .map(|lane| {
            let count = tests
                .iter()
                .filter(|test| kind(test.split("::").next().unwrap_or_default()) == lane)
                .count();
            (lane, count)
        })
        .collect()
}

/// Judges the lens's staged change after every gating check passed: the
/// faults that discard it, and the account for the report.
///
/// # Errors
/// The halts of git and of a check that cannot run.
pub(super) fn judge(
    cleanup: &Cleanup<'_>,
    before: &Before,
    change: &LensChange,
    record: &Path,
) -> Result<(Vec<String>, String), Error> {
    let failed = |error| worktree_failed(cleanup.store, &error);
    let mut files: BTreeSet<String> = cleanup.change.files.iter().cloned().collect();
    files.extend(change.files.iter().map(|(_, path)| path.clone()));
    let old = tests_of(cleanup, &files, true);
    let new = tests_of(cleanup, &files, false);
    // A test moved to another file keeps its name; one renamed or merged does not.
    let name_of = |test: &Test| test.rsplit("::").next().unwrap_or_default().to_owned();
    let names: BTreeSet<String> = new.iter().map(name_of).collect();
    let gone: Vec<&Test> = old
        .iter()
        .filter(|test| !names.contains(&name_of(test)))
        .collect();
    let said = said(record);
    let mut faults = Vec::new();
    for test in protected(cleanup) {
        if !new.contains(&test) {
            faults.push(format!(
                "removes or renames {test}, which a must's command names; keep it, and merge \
                 into it instead"
            ));
        }
    }
    for test in &gone {
        let name = test.split("::").last().unwrap_or_default();
        let recorded = said
            .removed
            .iter()
            .any(|removal| removal.tests.iter().any(|said| said.contains(name)));
        if !recorded {
            faults.push(format!(
                "removes {test} and records no break for it in `removed`"
            ));
        }
    }
    let diff = git::git(
        &cleanup.tree,
        &["diff", "--cached", "-U0", "--no-renames", "HEAD"],
    )
    .map_err(failed)?;
    let mut account = String::new();
    let outside_tests = |file: &str| !is_test_path(file);
    match &before.coverage {
        Ok((command, was)) => match measure(cleanup, command, "after") {
            Err(why) => faults.push(format!("after your change, {why}")),
            Ok(now) => {
                let lost = coverage::lost(was, &now, &diff);
                if !lost.is_empty() {
                    let shown: Vec<&String> = lost.iter().take(SHOWN).collect();
                    faults.push(format!(
                        "{} line(s) a test ran before are run by no test now: {}",
                        lost.len(),
                        shown
                            .iter()
                            .map(|line| line.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
                let (covered, measured) = was.totals(&outside_tests);
                let (covered_now, measured_now) = now.totals(&outside_tests);
                account.push_str(&format!(
                    "\n  coverage by `{command}`, lines outside test files: {covered} of \
                     {measured} before, {covered_now} of {measured_now} after; lines run \
                     before and not after: {}",
                    lost.len()
                ));
            }
        },
        Err(why) => {
            let first = why.lines().next().unwrap_or_default();
            let rest = match cleanup.gate.count() {
                0 => "the lens's word alone".to_owned(),
                count => {
                    format!("the lens's word and its breaks, run against the {count} gating checks")
                }
            };
            account.push_str(&format!(
                "\n  coverage not measured: {first}; that the tests left catch what the \
                 removed ones caught rests on {rest}"
            ));
        }
    }
    if faults.is_empty() {
        let written = coverage::written(&diff);
        let max = cleanup
            .settings
            .tests
            .as_ref()
            .map_or(0, |rule| rule.breaks_max);
        let mut run = Vec::new();
        for removal in said.removed.iter().take(max) {
            match run_break(cleanup, before, removal, &written)? {
                Some(fault) => faults.push(fault),
                None => run.push(format!(
                    "{}:{} (for {}; caught by {})",
                    removal.file,
                    removal.line,
                    removal.tests.join(", "),
                    removal.caught_by
                )),
            }
        }
        if said.removed.len() > max {
            account.push_str(&format!(
                "\n  breaks not run, past clean.tests.breaks_max: {}",
                said.removed.len() - max
            ));
        }
        if !run.is_empty() {
            account.push_str(&format!(
                "\n  breaks run by super-code, each caught: {}",
                run.join("; ")
            ));
        }
    }
    let lane_text = |tests: &[Test]| {
        lanes(tests)
            .into_iter()
            .map(|(lane, count)| format!("{lane} {count}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut text = format!(
        "\n  tests in the files of the job and the lens (counted): {} -> {}; before: {}; \
         after: {}",
        old.len(),
        new.len(),
        lane_text(&old),
        lane_text(&new)
    );
    text.push_str(&account);
    for kept in &said.kept_unit {
        text.push_str(&format!("\n  unit test kept (its word): {kept}"));
    }
    for left in &said.left {
        text.push_str(&format!("\n  left, though it should go (its word): {left}"));
    }
    Ok((faults, text))
}
