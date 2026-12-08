//! Provides the prompt of each clean-up lens, built by super-code from the job's own
//! facts, to support freehand agents that each see one lens and its limits so that a
//! lens is told what it may change and what it must leave behind, and not how to do its
//! work.

use std::path::Path;

use super::Cleanup;

/// The harness's rule for the comment that opens each code file, which the
/// commenting skill leaves to super-code; the lens's gate checks it is there.
macro_rules! opening_rule {
    () => {
        "Every code file of the job's change opens with a comment of at most two lines, in \
         the file's own comment syntax, that says what the file is for, along the lines of: \
         used for what, by doing what, so that what outcome, connecting to which modules (leave \
         out the connection when the file has none). It comes first, after only a shebang or \
         a line the language requires there. super-code checks that each such file opens with \
         one."
    };
}

/// What each writing lens is for; the method is the agent's, by its skills.
fn task(lens: &str) -> &'static str {
    match lens {
        "prune" => {
            "Your lens is pruning. Remove the dead and old code of the job's change, including \
             code the change made dead, and fix its code smells and code rot, by the skill you \
             were handed. Leave tests to the tests lens, which comes later and is held to the \
             coverage it finds: remove a test only with the dead code it tested."
        }
        "ergonomics" => {
            "Your lens is ergonomics and code philosophy. Make the job's changed code easy to \
             read, call and change, by the skills you were handed: names, signatures, and the \
             shape of each function."
        }
        "commenting" => concat!(
            "Your lens is commenting. Make the comments of the job's changed code right, by the \
             skill you were handed: delete comments that restate the code, write the \
             non-obvious why, and keep every flag. Earlier lenses have run, so the comments \
             must describe the code as it is now. ",
            opening_rule!()
        ),
        _ => concat!(
            "This change is small, so you are its only clean-up pass. By the skills you were \
             handed: remove dead code, fix poor names and smells, and make the comments \
             right. ",
            opening_rule!(),
            " Remove and merge no test: a change this small gets no tests lens, and no program \
             would check what a removed test caught."
        ),
    }
}

fn list(items: &[String]) -> String {
    match items.is_empty() {
        true => "none".to_owned(),
        false => items.join(", "),
    }
}

fn the_change(cleanup: &Cleanup<'_>, to: &str) -> String {
    format!(
        "Job {job} of this repository is done and its validation passed. Its change is `git \
         diff {base} {to}`, run in {tree}. Read that diff first.",
        job = cleanup.place.job,
        base = cleanup.base,
        tree = cleanup.tree.display(),
    )
}

/// What a lens may do beyond the job's files.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Reach {
    /// The job's files only, and no new file.
    Job,
    /// Also the callers of a name of the job's code that it renames.
    Renames,
    /// Also the callers of what it moves, splits, merges or renames, and new files.
    Structure,
    /// Also new test files, and added lines in a test file outside the job.
    Tests,
}

/// The rule that resolves first and labels only what is left.
fn resolve_rule(record: &Path, reach: Reach) -> String {
    let moves = match reach {
        Reach::Job => "",
        _ => ", \"moves\": [{\"from\": \"old name or path\", \"to\": \"new name or path\"}]",
    };
    format!(
        "\
## Resolve, then label

Resolve each problem you find in the job's change now, in this run. Leave a label only for a \
problem you cannot resolve here, or that is not worth resolving: a comment `SMELL: <the \
problem, and why it is left>` at its place in the code, in one or two plain sentences. A pass \
that finds problems and fixes none where a fix was possible has not done its job; the report \
shows how many you resolved and how many you labelled.

When you end, write to {record}:
{{\"resolved\": [\"file:line what you fixed\"]{moves}}}
",
        record = record.display(),
    )
}

/// The limits super-code checks when a writing agent ends.
fn limits(cleanup: &Cleanup<'_>, reach: Reach) -> String {
    let commands: String = cleanup
        .gate
        .commands()
        .iter()
        .map(|command| format!("  - `{command}`\n"))
        .collect();
    let files = list(&cleanup.change.files);
    let added = list(&cleanup.change.added);
    let scope = match reach {
        Reach::Job => format!(
            "- Change only these files: {files}.\n- Make no new file: super-code never keeps \
             one. You may delete a file only if the job added it: {added}.\n"
        ),
        Reach::Renames => format!(
            "- Change only these files: {files}. One exception: when you rename a name of the \
             job's change, change the callers in other files too, and record the rename in \
             `moves`. super-code keeps a change to another file only when a recorded rename \
             explains it: the file loses a line with the old name and gains one with the new.\n\
             - Make no new file: super-code never keeps one. You may delete a file only if the \
             job added it: {added}.\n"
        ),
        Reach::Structure => format!(
            "- The job's files are: {files}. When you move, split, merge or rename a module, \
             type or function of the job's change, change its callers in other files too, and \
             record each in `moves` (a path or a name). super-code keeps a change to another \
             file only when a recorded move explains it: the file loses a line with the old \
             path or name and gains one with the new.\n- You may add files in the folders of \
             the job's files. super-code never keeps cache or build output. You may delete a \
             file only if the job added it: {added}.\n"
        ),
        Reach::Tests => format!(
            "- Change only these files: {files}, and in them only test code: the code under \
             test stays as it is.\n- Outside them, you may only add lines to a test file: to \
             merge a test of the job into an older test that checks the same behaviour, or to \
             register a new test file. Remove nothing outside them; an older test that should \
             go is named in `left`.\n- You may add new files only as test files, in a tests \
             folder or named as one. You may delete a file only if the job added it: {added}.\n"
        ),
    };
    format!(
        "\
## Limits

super-code checks these when you end. If you break one, it gives you the problem once; then \
it discards all your work.
{scope}- Do not change what the code does. When you end, super-code runs each of these \
commands in this folder, and each must pass as it did before:
{commands}- Do not remove a comment flagged `SMELL:`, `SAFETY:`, `WARNING:` or `HAZARD:` while \
its problem is in the code. When you resolve that problem, remove its flag in the same change.
- Do not commit, and run no git command that changes the index, a branch or history. \
super-code commits your work.
- Work on the job's change. Leave older code alone, unless the change made it dead.

End with a short report: what you resolved, what you labelled and why.
"
    )
}

/// The prompt of a writing lens: prune, ergonomics, commenting or the small pass.
pub(super) fn writer(cleanup: &Cleanup<'_>, lens: &str, record: &Path) -> String {
    let reach = if lens == "ergonomics" {
        Reach::Renames
    } else {
        Reach::Job
    };
    format!(
        "## Your task\n\n{}\n\n{}\n\n{}\n{}",
        the_change(cleanup, &cleanup.validated),
        task(lens),
        resolve_rule(record, reach),
        limits(cleanup, reach)
    )
}

/// The prompt of the tests lens: what good looks like, and how super-code
/// holds it, not how to do it.
pub(super) fn tests(cleanup: &Cleanup<'_>, record: &Path, protected: &[String]) -> String {
    let breaks_max = cleanup
        .settings
        .tests
        .as_ref()
        .map_or(0, |rule| rule.breaks_max);
    format!(
        "\
## Your task

{change}

Your lens is tests. The job's agents wrote tests as they worked. Leave the fewest tests that \
still catch everything the job's tests catch, by the skills you were handed. Good looks like \
few, broad tests that drive real behaviour through the public surface, so that when \
something breaks, a whole test fails: integration and contract tests, and for a rule that \
must hold for the life of the repository, one fitness test that holds as much of it as it \
can. Merge small tests into broader ones. Delete a test that restates the implementation, \
repeats another, or can never fail. Keep a unit test only where the skills' bar for one is \
met: dense logic with many cases that an outer test cannot reach cheaply. A count of \
assertions is not coverage: a test is worth what it would catch.

## How super-code holds you

When you end, super-code counts the tests in the job's files and yours, before and after, \
with their lanes by folder (`tests/fitness/`, `tests/contract/`, `tests/integration/`; a \
test inside a code file is a unit test). It runs the suite with line coverage before and \
after your change, where it can: a line that a test ran before and no test runs now \
discards your work. Then it applies each break you record, one at a time, and runs the \
tests: a break that every test passes discards your work.

A break is one line of the code under test, not of a test and not one you wrote, changed \
so that what a removed test checked goes wrong: the change that the removed test would have \
caught. Give one for each group of removed tests that checked the same behaviour; \
super-code runs at most {breaks_max}.

These tests are named by the commands of the job's musts, so they stay, under the same \
names, in the same files; you may merge other tests into them: {protected}.

When you end, write to {record}:
{{\"removed\": [{{\"tests\": [\"path::name\"], \"caught_by\": \"path::name of the test \
that catches it now\", \"break\": {{\"file\": \"path from the repository's top\", \
\"line\": 12, \"to\": \"the whole line, broken\"}}}}], \"kept_unit\": [{{\"test\": \
\"path::name\", \"why\": \"one sentence\"}}], \"left\": [\"path::name, and why it should \
go but stays\"], \"resolved\": [\"file:line what you changed\"]}}
Each test you remove, merge or rename goes in one `removed` entry under its old name. Each \
unit test you keep goes in `kept_unit` with its reason.

{limits}",
        change = the_change(cleanup, &cleanup.validated),
        protected = list(protected),
        record = record.display(),
        limits = limits(cleanup, Reach::Tests),
    )
}

/// The prompt of the fix of the audit's findings: the agent decides, finding
/// by finding, to fix it or leave it, and gives a reason for each one left.
pub(super) fn fix(cleanup: &Cleanup<'_>, findings: &[String], record: &Path) -> String {
    let findings: String = findings
        .iter()
        .enumerate()
        .map(|(at, finding)| format!("- F{} {finding}\n", at + 1))
        .collect();
    format!(
        "## Your task\n\n{}\n\nAn audit of the cleaned-up result reported these findings. \
         Decide for each one: fix it, or leave it. Fix it when it is a real defect and the fix \
         is safe here; leave it when it is not a defect, or the fix is too large or too risky \
         for this change. Change nothing else. A test that is wrong may be changed, never \
         removed: super-code counts the tests and fails a fix that drops one. No person is asked: your decision stands, and \
         every finding you leave is shown to the person at the end with your reason.\n{findings}\n\
         When you end, write to {}:\n\
         {{\"resolved\": [\"F1 file:line what you fixed\"], \"left\": [{{\"finding\": \"F2\", \
         \"reason\": \"why it is left\"}}]}}\n\
         Name every finding once, in `resolved` or in `left`.\n\n{}",
        the_change(cleanup, "HEAD"),
        record.display(),
        limits(cleanup, Reach::Job)
    )
}

/// The prompt of the architecture lens, which answers and then acts.
pub(super) fn architecture(cleanup: &Cleanup<'_>, record: &Path, brief: &Path) -> String {
    format!(
        "\
## Your question

{change}

Answer one question about this change: does it call for a material change to the structure \
of the repository, its modules and their boundaries? Start from the changed code and the \
modules it touches. This is not a review of the whole codebase. A fix inside one function is \
not a change of structure. Use the architecture skill you were handed to find and design the \
change; here you also make it.

IF the answer is yes, THEN make the change now: move, split, merge or rename what the change \
needs, and update its callers. Make it only when it can be made safely in this run and is \
worth it. IF it is too large for the gain, too far from the changed code, or the commands \
below cannot prove that behaviour is unchanged, THEN do not make it: leave a `SMELL:` label \
at its place, and write the design brief that the skill ends with to {brief}.

When you end, write to {record}:
{{\"answer\": \"yes\" or \"no\", \"reasons\": [\"one sentence each\"], \"resolved\": \
[\"file:line what you changed\"], \"moves\": [{{\"from\": \"old path or name\", \"to\": \
\"new path or name\"}}]}}

{limits}",
        change = the_change(cleanup, &cleanup.validated),
        record = record.display(),
        brief = brief.display(),
        limits = limits(cleanup, Reach::Structure),
    )
}

/// The prompt of the audit, which only reads.
pub(super) fn audit(cleanup: &Cleanup<'_>, findings: &Path) -> String {
    format!(
        "\
## Your task: the audit

{change} Clean-up passes have changed it since; review the whole result.

Look for defects that the job or its clean-up left: wrong behaviour, a broken edge case, a \
removed warning or `SMELL:` flag, dead code, a comment that no longer matches its code. You \
only read. Edit no file: super-code discards every edit.

Write your findings as JSON to {findings}:
{{\"findings\": [{{\"severity\": \"blocking\" or \"note\", \"file\": \"path from the \
repository root\", \"line\": 12, \"claim\": \"one sentence\", \"evidence\": \"what that line \
shows\"}}]}}
Each finding needs its file and line; super-code drops a finding without them. Mark a finding \
blocking only when the code is wrong, not when it could be better. No findings is a valid \
result: {{\"findings\": []}}.
",
        change = the_change(cleanup, "HEAD"),
        findings = findings.display(),
    )
}
