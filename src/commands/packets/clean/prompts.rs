//! Provides the prompt of each clean-up lens, built by super-code from the job's own
//! facts, to support freehand agents that each see one lens and its limits so that a
//! lens is told what it may change and not how to do its work.

use std::path::Path;

use super::Cleanup;

/// What each writing lens is for; the method is the agent's, by its skills.
fn task(lens: &str) -> &'static str {
    match lens {
        "prune" => {
            "Your lens is pruning. Remove the dead and old code of the job's change, including \
             code the change made dead, and fix its code smells and code rot, by the skill you \
             were handed."
        }
        "ergonomics" => {
            "Your lens is ergonomics and code philosophy. Make the job's changed code easy to \
             read, call and change, by the skills you were handed: names, signatures, and the \
             shape of each function."
        }
        "commenting" => {
            "Your lens is commenting. Make the comments of the job's changed code right, by the \
             skill you were handed: delete comments that restate the code, write the \
             non-obvious why, and keep every flag. Earlier lenses have run, so the comments \
             must describe the code as it is now."
        }
        _ => {
            "This change is small, so you are its only clean-up pass. By the skills you were \
             handed: remove dead code, fix poor names and smells, and make the comments right."
        }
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

/// The limits super-code checks when a writing agent ends.
fn limits(cleanup: &Cleanup<'_>) -> String {
    let commands: String = cleanup
        .gate
        .commands()
        .iter()
        .map(|command| format!("  - `{command}`\n"))
        .collect();
    format!(
        "\
## Limits

super-code checks these when you end. If you break one, it discards all your work.
- Change only these files: {files}.
- Make no new file: super-code never keeps one. You may delete a file only if the job \
added it: {added}.
- Do not change what the code does. When you end, super-code runs each of these commands \
in this folder, and each must pass as it did before:
{commands}- Do not remove a comment flagged `SMELL:`, `SAFETY:`, `WARNING:` or `HAZARD:` while \
the code it flags is there. You may reword it.
- Do not commit, and run no git command that changes the index, a branch or history. \
super-code commits your work.
- Work on the job's change. Leave older code alone, unless the change made it dead.
- Changing nothing is a valid result.

End with a short report: what you changed and why, or why you changed nothing.
",
        files = list(&cleanup.change.files),
        added = list(&cleanup.change.added),
    )
}

/// The prompt of a writing lens: prune, ergonomics, commenting or the small pass.
pub(super) fn writer(cleanup: &Cleanup<'_>, lens: &str) -> String {
    format!(
        "## Your task\n\n{}\n\n{}\n\n{}",
        the_change(cleanup, &cleanup.validated),
        task(lens),
        limits(cleanup)
    )
}

/// The prompt of the fix of the audit's blocking findings.
pub(super) fn fix(cleanup: &Cleanup<'_>, findings: &[String]) -> String {
    let findings: String = findings
        .iter()
        .map(|finding| format!("- {finding}\n"))
        .collect();
    format!(
        "## Your task\n\n{}\n\nAn audit of the cleaned-up result found these blocking defects. \
         Fix each one, and nothing else:\n{findings}\n{}",
        the_change(cleanup, "HEAD"),
        limits(cleanup)
    )
}

/// The prompt of the architecture lens, which answers and edits nothing.
pub(super) fn architecture(cleanup: &Cleanup<'_>, answer: &Path, brief: &Path) -> String {
    format!(
        "\
## Your question

{change}

Answer one question about this change only: does it call for a material change to the \
structure of the repository, its modules and their boundaries? Look at the changed code and \
the modules it touches. This is not a review of the whole codebase. A fix inside one function \
or file is not a change of structure. Use the architecture skill you were handed.

Edit no file of the repository. super-code discards every edit you make.

Write your answer as JSON to {answer}:
{{\"answer\": \"yes\" or \"no\", \"reasons\": [\"one sentence each\"]}}
IF the answer is yes, THEN also write the design brief that the skill ends with to {brief}. \
It starts a new piece of work, with its own validation.
",
        change = the_change(cleanup, &cleanup.validated),
        answer = answer.display(),
        brief = brief.display(),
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
