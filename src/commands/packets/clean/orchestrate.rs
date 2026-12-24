//! Provides cleanup instructions and agent launch, to support review of the merged job so that
//! the agent can plan work within the configured limits.

use std::path::Path;

use super::runs::{run_agent, stop_below};
use super::{Cleanup, Done, Outcome, position};
use crate::commands::run::{Checkpoint, Plan, require_idle};
use crate::config::policy;
use crate::error::Error;
use crate::packets::git;
use crate::store::{CleanStep, NewCleanStep, Session, Store};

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
    let required = if settings.required.is_empty() {
        "none".to_owned()
    } else {
        settings.required.join(", ")
    };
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

Required on this job, even for a tiny diff: {required}. The other concerns are optional.
{concerns}\
A skill named `audit-` forbids edits: give it to an agent that only reports, and that report \
to the agent that fixes.

Steps:
1. Inspect the diff and choose additional concerns, order and tier. Reserve a fresh critic \
for final review when required.
2. Record `super-code clean plan \"<plan and reasons>\" --concerns <titles>`. The CLI includes \
required titles automatically. This takes the place of `check pattern`.
3. Start a specialist with `super-code run --tier standard --summary --concern <titles> \
\"<assignment and evidence to return>\"`. This supplies the listed skills. Combine compatible \
inspections within skills_max, e.g. `--concern ergonomics,commenting` when both apply. \
Read the report and diff. Use a separate worker for repairs. \
For commenting, run `super-code codebase --only code --with-context` and check each changed \
source. Rust module comments start with `//!`.
4. Keep a change: `super-code clean keep --concern <title> --message \"<what changed>\"`. \
The first line of the message is the commit's subject in the person's `git log`: one plain \
sentence that says what changed; the why goes on the lines after it. super-code runs the \
musts and the limits below, then commits the change, or discards it and says why.
5. End each concern: `super-code clean outcome <title> done|nothing|not-done --reason \
\"<specific evidence>\"`. Required concerns need a completed specialist run and evidence, \
including when nothing needs changing. Explain any blocked work with not-done.
6. After cleanup, start final review separately with `super-code run --tier standard --summary \
--concern review \"<read-only assignment>\"` if selected. Resolve the findings and record \
the review outcome. Delivery waits for all required evidence.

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
- If a worker pauses, keep its checkout and report the reason from `super-code downtime {job}`. \
Do not keep or discard unfinished work. On return, use `super-code run --resume <RUN> --summary` \
with the worker's latest run number to continue its assignment before judging the change.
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
    let outstanding = if Checkpoint::read(&cleanup.folder)?.is_some() {
        continuation(cleanup)?
    } else {
        git::discard(&cleanup.tree).map_err(failed)?;
        None
    };
    let ran = run_agent(
        cleanup,
        &cleanup.tree,
        "orchestrator",
        (CLEAN_ORCHESTRATION, None),
        &prompt(cleanup),
        outstanding,
    );
    if ran.is_err() {
        super::runs::drain_previous(cleanup.place, cleanup.store)?;
    }
    let ran = ran?;
    let (left, still) = stop_below(cleanup.place, cleanup.store, ran.run)?;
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
    require_idle(cleanup.store, &cleanup.place.job)?;
    // Keep a recoverable copy of edits the orchestrator never handed in.
    // Only changes accepted through the cleanup gate go into the result.
    let mut detail = "it ended".to_owned();
    let dirty = git::git(&cleanup.tree, &["status", "--porcelain"]).map_err(failed)?;
    if !dirty.is_empty() {
        let path = cleanup.save_patch(
            &cleanup.tree,
            "HEAD",
            &format!("unsubmitted-{}.patch", ran.run),
        )?;
        detail.push_str(&format!(
            ". Unsubmitted edits are saved at {}",
            path.display()
        ));
    }
    git::discard(&cleanup.tree).map_err(failed)?;
    if let Some(outstanding) = continuation(cleanup)? {
        return Err(refused(format!(
            "required cleanup still needs evidence. {outstanding}Continue with `super-code clean {}`",
            cleanup.place.job
        )));
    }
    Ok(Done::new("ended", &ran.attempts, detail))
}

/// A restart after the vendor exits may still owe inspections. Keep the
/// checkpoint, including its run budget, until their outcomes are recorded.
fn continuation(cleanup: &Cleanup<'_>) -> Result<Option<String>, Error> {
    if cleanup.settings.required.is_empty() {
        return Ok(None);
    }
    let job = &cleanup.place.job;
    let steps = cleanup.store.clean_steps(job)?;
    let required = &cleanup.settings.required;
    let missing = pending(required, &steps);
    if missing.is_empty() {
        return Ok(None);
    }
    // Recording an existing result costs no worker slot. Do not pay for
    // another owner turn if a required inspection cannot start.
    if let Some(checkpoint) = Checkpoint::read(&cleanup.folder)? {
        let sessions = cleanup.store.sessions(job)?;
        let workers = checkpoint.workers(&sessions);
        if missing.iter().any(|title| {
            (*title == "review" && !current_review(&steps))
                || completed_inspector(&steps, title, &workers).is_none()
        }) {
            super::require_worker_slot(&workers, cleanup.settings.max_runs)?;
        }
    }
    Ok(Some(format!(
        "Required cleanup inspections: {}. Outstanding: {}. Use `super-code run --tier standard --concern <titles> --summary <assignment>` for outstanding inspections. \
         Record each with `super-code clean outcome <title> done|nothing --reason <evidence>`. \
         Run review separately on the final kept change. Reuse completed work.\n",
        required.join(", "),
        missing.join(", ")
    )))
}

fn refused(reason: impl Into<String>) -> Error {
    Error::CheckRefused {
        reason: reason.into(),
    }
}

fn last_change(steps: &[CleanStep]) -> &str {
    steps
        .iter()
        .rev()
        .find(|step| step.step.starts_with("keep-") && step.status == "committed")
        .map_or("validated", |step| step.step.as_str())
}

/// A later keep invalidates the critic's decision. A later assignment,
/// even if interrupted, supersedes any older decision for that concern.
pub(in crate::commands) fn inspection<'a>(
    steps: &'a [CleanStep],
    title: &str,
) -> Option<&'a CleanStep> {
    let name = format!("inspection:{title}");
    steps.iter().find(|step| step.step == name)
}

pub(in crate::commands) fn current_review(steps: &[CleanStep]) -> bool {
    inspection(steps, "review").is_none_or(|step| step.detail == last_change(steps))
}

pub(in crate::commands) fn require_current_review(
    store: &Store,
    job: &str,
    run: i64,
) -> Result<(), Error> {
    let steps = store.clean_steps(job)?;
    if current_review(&steps) && inspection(&steps, "review").is_some_and(|step| step.runs == [run])
    {
        return Ok(());
    }
    Err(refused(
        "cannot resume a superseded review. Start a fresh critic with `--concern review`",
    ))
}

fn completed_inspector(steps: &[CleanStep], title: &str, workers: &[&Session]) -> Option<i64> {
    let run = *inspection(steps, title)?.runs.first()?;
    workers
        .iter()
        .any(|worker| worker.run == run && worker.status == "completed" && worker.step.is_none())
        .then_some(run)
}

fn pending<'a>(required: &'a [String], steps: &[CleanStep]) -> Vec<&'a str> {
    required
        .iter()
        .map(String::as_str)
        .filter(|title| {
            let Some(assignment) = inspection(steps, title) else {
                return true;
            };
            let name = format!("concern:{title}");
            let accepted = steps.iter().any(|step| {
                step.step == name
                    && matches!(step.status.as_str(), "done" | "nothing")
                    && !step.detail.trim().is_empty()
                    && !step.runs.is_empty()
                    && step.runs == assignment.runs
            });
            !accepted || (*title == "review" && !current_review(steps))
        })
        .collect()
}

/// Resolve the project's own concern list before fitting a worker prompt.
/// The worker still follows the usual checkout, checkpoint and run limits.
pub(in crate::commands) fn assign_inspection(
    store: &Store,
    plan: &mut Plan,
    titles: &[String],
) -> Result<String, Error> {
    let outside =
        || refused("--concern needs an active cleanup orchestrator and its merged checkout");
    let job = plan.job.as_deref().ok_or_else(outside)?;
    let record = store.job(job)?.ok_or_else(outside)?;
    let dir = Path::new(&record.dir);
    let sessions = store.sessions(job)?;
    let owner = Checkpoint::cleanup(
        &dir.join("clean"),
        job,
        &sessions,
        crate::halt::calling_run(),
    )?;
    if plan.packet.is_some() || plan.cwd != owner.project || plan.config != owner.config {
        return Err(outside());
    }
    let project = dir.ancestors().nth(3).ok_or_else(outside)?;
    let table = super::checked_table(project, store)?;
    let settings = table.clean();
    let steps = store.clean_steps(job)?;
    if !steps.iter().any(|step| step.step == "plan") {
        return Err(refused(
            "record the cleanup plan with `super-code clean plan` first",
        ));
    }
    let base = record.base.ok_or_else(outside)?;
    let mut instructions = format!(
        "Inspect `git diff {base} HEAD` independently. Read the changed files. \
         Report evidence and actionable findings for each concern. Do not edit, delegate, or deliver.\n"
    );
    let mut skills = Vec::new();
    for (at, title) in titles.iter().enumerate() {
        let concern = settings
            .concerns
            .iter()
            .find(|item| item.title == *title)
            .ok_or_else(|| refused(format!("unknown cleanup concern `{title}`")))?;
        if titles[..at].contains(title) {
            return Err(refused(format!("duplicate cleanup concern `{title}`")));
        }
        if title == "review" {
            if titles.len() != 1
                || plan.purpose == "tier-small"
                || plan.role.as_deref().is_some_and(|role| role != "critic")
            {
                return Err(refused(
                    "review needs a fresh, separate critic at tier standard or higher",
                ));
            }
            let mut missing = pending(&settings.required, &steps);
            missing.retain(|title| *title != "review");
            if !missing.is_empty() {
                return Err(refused(format!(
                    "finish the required inspections before review: {}",
                    missing.join(", ")
                )));
            }
            plan.role = Some("critic".into());
        }
        instructions.push_str(&format!("- {title}: {}\n", concern.description));
        for name in &concern.skills {
            if !skills.contains(name) {
                skills.push(name.clone());
            }
        }
    }
    if skills.len() > table.skills_max() {
        return Err(refused(format!(
            "these concerns need {} skills. Split them across runs within skills_max ({})",
            skills.len(),
            table.skills_max()
        )));
    }
    let names = titles.join(",");
    if plan.label.is_none() {
        plan.label = crate::commands::run::short_label(&names.replace(',', " + ")).ok();
    }
    plan.skills = skills;
    plan.skills_from = format!("concern:{names}");
    Ok(instructions)
}

/// Record the actual inspector, including a continuation. A critic can
/// help with any concern, so the role alone cannot identify final review.
pub(in crate::commands) fn begin_inspection(
    store: &Store,
    job: &str,
    run: i64,
    titles: &str,
) -> Result<(), Error> {
    let steps = store.clean_steps(job)?;
    for title in titles.split(',') {
        store.set_clean_step(&NewCleanStep {
            job,
            step: &format!("inspection:{title}"),
            position: position::INSPECTION,
            status: "started",
            purpose: None,
            runs: &[run],
            detail: last_change(&steps),
            added: None,
            removed: None,
        })?;
    }
    Ok(())
}

pub(super) fn evidence(
    cleanup: &Cleanup<'_>,
    title: &str,
    outcome: Outcome,
    reason: &str,
) -> Result<Vec<i64>, Error> {
    let job = &cleanup.place.job;
    let required = cleanup.settings.required.iter().any(|name| name == title);
    let steps = cleanup.store.clean_steps(job)?;
    if outcome == Outcome::NotDone || (!required && inspection(&steps, title).is_none()) {
        return Ok(Vec::new());
    }
    if reason.is_empty() {
        return Err(refused(format!(
            "give the evidence for {title} with --reason"
        )));
    }
    let sessions = cleanup.store.sessions(job)?;
    let owner = Checkpoint::cleanup(&cleanup.folder, job, &sessions, crate::halt::calling_run())?;
    let Some(run) = completed_inspector(&steps, title, &owner.workers(&sessions)) else {
        return Err(refused(format!(
            "no completed inspection for {title}. Use `super-code run --tier standard --concern {title}` first"
        )));
    };
    if title == "review" && !current_review(&steps) {
        return Err(refused(
            "the result changed since review. Ask a fresh critic to review the kept changes",
        ));
    }
    let dirty = git::git(&cleanup.tree, &["status", "--porcelain"])
        .map_err(|error| super::worktree_failed(cleanup.store, &error))?;
    if !dirty.is_empty() {
        return Err(refused(
            "the checkout has uncommitted changes. Use `clean keep` before recording evidence",
        ));
    }
    if title == "commenting" {
        let missing = super::undone::openings(cleanup);
        if !missing.is_empty() {
            return Err(refused(format!(
                "fix the opening comments with `clean keep` first. {}",
                missing.join("\n")
            )));
        }
    }
    Ok(vec![run])
}
