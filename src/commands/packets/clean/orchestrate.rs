//! Provides the start of the clean-up orchestrator and its fixed text — the job's change,
//! the concerns, the limits and the policy — to support one agent that plans the clean-up
//! so that which concerns apply, in what order and by whom is judged, not hard-coded.

use super::runs::{run_agent, stop_below};
use super::{Cleanup, Done, position};
use crate::config::policy;
use crate::error::Error;
use crate::packets::git;

/// The purpose of the clean-up orchestrator.
pub(in crate::commands) const CLEAN_ORCHESTRATION: &str = "code-clean-orchestration";

/// The text the clean-up orchestrator starts with, then the policy.
fn prompt(cleanup: &Cleanup<'_>) -> String {
    let job = &cleanup.place.job;
    let concerns: String = cleanup
        .settings
        .concerns
        .iter()
        .map(|concern| {
            let description = concern.description.split_whitespace().collect::<Vec<_>>();
            let skills = match concern.skills.is_empty() {
                true => " Skills: none listed.".to_owned(),
                false => format!(" Skills: {}.", concern.skills.join(", ")),
            };
            format!("- `{}`: {}{skills}\n", concern.title, description.join(" "))
        })
        .collect();
    let files = cleanup.change.files.join(", ");
    let commands = cleanup.gate.commands();
    let musts = match commands.is_empty() {
        true => "none has a command".to_owned(),
        false => commands
            .iter()
            .map(|command| format!("`{command}`"))
            .collect::<Vec<_>>()
            .join(", "),
    };
    let settings = &cleanup.settings;
    format!(
        "\
## The clean-up of job {job}

You are the clean-up orchestrator of job {job}. The job's work is validated and committed. \
Agents clean it up. You plan, start them, read their work, and keep it. You do not write the \
work yourself.

Files:
- Your worktree: {tree}, on the branch super-code/{job}/merged. All work happens in it, one \
writer at a time.
- The job's change: `git diff {base} {validated}`. Its files: {files}.
- The clean-up so far: `git diff {validated} HEAD`.

Concerns. Each is a goal, not a method:
{concerns}\
A skill named `audit-` forbids edits: give it to an agent that only reports, and that report \
to the agent that fixes.

Steps:
1. Read the job's change. By the policy below, decide which concerns apply, their order, \
the pattern, and each agent's tier, effort and skills.
2. Record the plan: `super-code clean plan \"<concerns in order, pattern, agents, and why>\" \
--concerns <title>,..`, naming the concerns that apply. It takes the place of `check pattern`.
3. FOR EACH concern in your order: start agents with `super-code run`. When one ends, read its \
diff.
4. Keep a change: `super-code clean keep --concern <title> --message \"<what changed>\"`. \
The first line of the message is the commit's subject in the person's `git log`: one plain \
sentence that says what changed; the why goes on the lines after it. super-code runs the \
musts and the limits below, then commits the change, or discards it and says why.
5. End each concern: `super-code clean outcome <title> done|nothing|not-done --reason \
\"<why>\"`. A concern with no outcome is reported as not done.
Do this UNTIL every concern has an outcome, OR a limit below is reached.

Limits, held by `clean keep`:
- [ ] Change only the files of the job's change. A file outside it: add `--outside <path>` to \
`clean keep`, and give the reason in the message. A new file goes in a folder of the job's \
files.
- [ ] Every must still passes: {musts}.
- [ ] Keep each `SMELL:`, `SAFETY:`, `WARNING:` and `HAZARD:` comment while the code it flags \
stays.
- [ ] Remove a test only when every line the tests ran before is still run by a test.
- [ ] Every code file a change touches opens with a comment of at most 2 lines that says what \
the file is for.
- [ ] Commit only with `clean keep`.
- [ ] Time: {minutes} minutes. Agents: at most {max_runs} runs.

Stops:
- IF super-code prints a line that starts with `super-code HALT:`, THEN stop at once, and end \
with that line.

End with a short report: the plan, each concern's outcome, and each agent with its tier, \
effort and skills.

# The policy

{policy}
",
        tree = cleanup.tree.display(),
        base = cleanup.base,
        validated = cleanup.validated,
        minutes = settings.minutes,
        max_runs = settings.max_runs,
        policy = policy::text(&cleanup.place.project).trim_end(),
    )
}

/// Runs the clean-up orchestrator to its end, within the time limit, and
/// leaves nothing it did not keep.
///
/// # Errors
/// The halts of a run that cannot start, and of git.
pub(super) fn orchestrate(cleanup: &Cleanup<'_>) -> Result<Done, Error> {
    let failed = |error| super::super::merge::worktree_failed(cleanup.store, &error);
    git::discard(&cleanup.tree).map_err(failed)?;
    let seconds = cleanup.settings.minutes * 60;
    let ran = run_agent(
        cleanup,
        "orchestrator",
        CLEAN_ORCHESTRATION,
        &prompt(cleanup),
        seconds,
    )?;
    let (left, still) = stop_below(cleanup, ran.run)?;
    if !left.is_empty() {
        let ids = |runs: &[i64]| {
            runs.iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut detail = format!(
            "Stopped: {} agent run(s) were still at work when the clean-up orchestrator ended \
             (run {}); what they had not handed over is not in the result.",
            left.len(),
            ids(&left)
        );
        if !still.is_empty() {
            detail += &format!(
                " Run {} had not stopped when this was written.",
                ids(&still)
            );
        }
        let stopped = Done::new("stopped", &left, detail);
        cleanup.record("stopped", position::STOPPED, None, &stopped)?;
    }
    // What it left unkept is not the clean-up's result.
    git::discard(&cleanup.tree).map_err(failed)?;
    let status = match ran.completed {
        true => "ended",
        false => "failed",
    };
    let detail = match ran.completed {
        true => "it ended".to_owned(),
        false => format!("its run ended {}", ran.status),
    };
    Ok(Done::new(status, &[ran.run], detail))
}
