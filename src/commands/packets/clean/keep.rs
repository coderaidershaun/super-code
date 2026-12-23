//! Provides the cleanup plan and acceptance checks, to support agent-led reviews so that the
//! CLI decides which changes to commit.

use std::path::Path;

use super::super::merge::{project_in, worktree_failed};
use super::super::validated::subject_line;
use super::{Cleanup, Done, Outcome, position, testing};
use crate::commands::codebase::{MAX_OPENING_LINES, opening_fault};
use crate::commands::run::Checkpoint;
use crate::error::Error;
use crate::halt;
use crate::packets::git::{self, Committed};
use crate::packets::scope::{self, StagedChange};

fn refused(reason: String) -> Error {
    Error::CheckRefused { reason }
}

/// Only the clean-up orchestrator of this job, or a run resumed from it,
/// records the clean-up, and only while it runs.
///
/// # Errors
/// [`Error::CheckRefused`] and the errors of the store.
pub(super) fn refuse_unless_orchestrator(cleanup: &Cleanup<'_>) -> Result<(), Error> {
    let job = &cleanup.place.job;
    cleanup.store.close_abandoned_runs()?;
    let sessions = cleanup.store.sessions(job)?;
    Checkpoint::cleanup(&cleanup.folder, job, &sessions, halt::calling_run())?;
    let status = cleanup.store.job(job)?.map(|job| job.status);
    if status.as_deref() != Some("cleaning") {
        return Err(refused(format!("job {job} is not being cleaned up")));
    }
    Ok(())
}

fn concern_known(cleanup: &Cleanup<'_>, concern: &str) -> Result<usize, Error> {
    let concerns = &cleanup.settings.concerns;
    concerns
        .iter()
        .position(|known| known.title == concern)
        .ok_or_else(|| {
            let titles: Vec<&str> = concerns.iter().map(|known| known.title.as_str()).collect();
            refused(format!(
                "there is no concern `{concern}`; the concerns are: {}",
                titles.join(", ")
            ))
        })
}

/// Records the plan. With `concerns`, the concerns it applies: each other
/// concern without an outcome ends as not applicable, for the plan's reason.
///
/// # Errors
/// [`Error::CheckRefused`] for an empty plan or an unknown concern, and the
/// errors of the store.
pub(super) fn plan(
    cleanup: &Cleanup<'_>,
    plan: &str,
    concerns: Option<&[String]>,
) -> Result<String, Error> {
    let plan = plan.trim();
    if plan.is_empty() {
        return Err(refused("give the plan".to_owned()));
    }
    for concern in concerns.unwrap_or_default() {
        concern_known(cleanup, concern)?;
    }
    let done = Done::new("planned", &[], plan.to_owned());
    cleanup.record("plan", position::PLAN, None, &done)?;
    let Some(applied) = concerns else {
        return Ok("plan recorded\n".to_owned());
    };
    let ended: Vec<String> = cleanup
        .store
        .clean_steps(&cleanup.place.job)?
        .into_iter()
        .map(|step| step.step)
        .collect();
    let mut skipped = Vec::new();
    for (at, concern) in cleanup.settings.concerns.iter().enumerate() {
        let step = format!("concern:{}", concern.title);
        if applied.contains(&concern.title) || ended.contains(&step) {
            continue;
        }
        let done = Done::new("not-applicable", &[], plan.to_owned());
        let at = position::CONCERN + i64::try_from(at).unwrap_or(0);
        cleanup.record(&step, at, Some(&concern.title), &done)?;
        skipped.push(concern.title.as_str());
    }
    Ok(match skipped.is_empty() {
        true => "plan recorded\n".to_owned(),
        false => format!("plan recorded; not applicable: {}\n", skipped.join(", ")),
    })
}

/// # Errors
/// [`Error::CheckRefused`] for an unknown concern or a not-done with no
/// reason, and the errors of the store.
pub(super) fn outcome(
    cleanup: &Cleanup<'_>,
    concern: &str,
    outcome: Outcome,
    reason: &str,
) -> Result<String, Error> {
    let at = concern_known(cleanup, concern)?;
    let reason = reason.trim();
    if outcome == Outcome::NotDone && reason.is_empty() {
        return Err(refused(
            "give the reason the concern is not done".to_owned(),
        ));
    }
    let done = Done::new(outcome.as_str(), &[], reason.to_owned());
    let step = format!("concern:{concern}");
    let at = i64::try_from(at).unwrap_or(0);
    cleanup.record(&step, position::CONCERN + at, Some(concern), &done)?;
    Ok(format!("{concern} {} recorded\n", outcome.as_str()))
}

/// The runs below the clean-up orchestrator that have ended and that no
/// earlier keep names: the agents whose work this change holds.
fn runs_since_last_keep(
    cleanup: &Cleanup<'_>,
    kept: &[crate::store::CleanStep],
) -> Result<Vec<i64>, Error> {
    let job = &cleanup.place.job;
    let sessions = cleanup.store.sessions(job)?;
    let pending = Checkpoint::cleanup(&cleanup.folder, job, &sessions, halt::calling_run())?;
    let earlier: Vec<i64> = kept
        .iter()
        .filter(|step| step.step.starts_with("keep-"))
        .flat_map(|step| step.runs.iter().copied())
        .collect();
    let mut runs: Vec<i64> = pending
        .workers(&sessions)
        .iter()
        .filter(|run| run.status != "running" && !earlier.contains(&run.run))
        .map(|run| run.run)
        .collect();
    runs.sort_unstable();
    Ok(runs)
}

/// A new file that may be kept: in a folder of a file of the job's change,
/// or below one, or named with `--outside`.
fn may_add(cleanup: &Cleanup<'_>, outside: &[String], path: &str) -> bool {
    outside.iter().any(|named| named == path)
        || cleanup.change.files.iter().any(|file| {
            match Path::new(file)
                .parent()
                .map(|folder| folder.display().to_string())
            {
                None => true,
                Some(folder) if folder.is_empty() => true,
                Some(folder) => path.starts_with(&format!("{folder}/")),
            }
        })
}

/// Each code file the change adds or changes that does not open with a
/// short comment saying what it is for.
fn opening_faults(cleanup: &Cleanup<'_>, change: &StagedChange) -> Option<String> {
    let faults: Vec<String> = change
        .files
        .iter()
        .filter(|(status, _)| *status != 'D')
        .filter_map(|(_, file)| {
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

/// The problems that keep the staged change out, and the account of its tests.
fn problems(
    cleanup: &Cleanup<'_>,
    change: &StagedChange,
    outside: &[String],
) -> Result<(Vec<String>, String), Error> {
    let failed = |error| worktree_failed(cleanup.store, &error);
    let mut job = cleanup.change.clone();
    job.files.extend(outside.iter().cloned());
    job.added.extend(outside.iter().cloned());
    let mut problems = scope::check(&cleanup.tree, &job, change).map_err(failed)?;
    if !change.refused.is_empty() {
        problems.push(format!(
            "adds {} outside the folders of the job's files; name each with --outside to keep it",
            change.refused.join(", ")
        ));
    }
    problems.extend(opening_faults(cleanup, change));
    if !problems.is_empty() {
        return Ok((problems, String::new()));
    }
    let project = project_in(&cleanup.tree, cleanup.place, &cleanup.top);
    let failures = cleanup.gate.failures(cleanup.store, &project)?;
    if !failures.is_empty() {
        return Ok((failures, String::new()));
    }
    testing::account(cleanup, change)
}

/// Stages the change in the worktree, holds it to every must and limit, and
/// commits it on the job's branch, or discards it and says why.
///
/// # Errors
/// [`Error::CheckRefused`] when the change is discarded or the concern is
/// unknown; the halts of git and of a check that cannot run.
pub(super) fn keep(
    cleanup: &Cleanup<'_>,
    concern: &str,
    message: &str,
    outside: &[String],
) -> Result<String, Error> {
    concern_known(cleanup, concern)?;
    if let Some(running) = cleanup
        .store
        .sessions(&cleanup.place.job)?
        .iter()
        .find(|run| {
            run.status == "running"
                && Some(run.run) != halt::calling_run()
                && !crate::commands::run::is_lead(run)
        })
    {
        return Err(refused(format!(
            "run {} is still writing. Wait for it before keeping the change",
            running.run
        )));
    }
    let tree = &cleanup.tree;
    let failed = |error| worktree_failed(cleanup.store, &error);
    let allowed = |path: &str| may_add(cleanup, outside, path);
    let change = scope::stage_change(tree, &cleanup.never, &allowed).map_err(failed)?;
    if change.is_empty() && change.refused.is_empty() {
        return Ok("nothing to keep: the worktree has no change\n".to_owned());
    }
    let (mut problems, account) = problems(cleanup, &change, outside)?;
    let kept = cleanup.store.clean_steps(&cleanup.place.job)?;
    let number = kept
        .iter()
        .filter(|step| step.step.starts_with("keep-"))
        .count()
        + 1;
    let step = format!("keep-{number}");
    let at = position::KEEP + i64::try_from(number).unwrap_or(0);
    let runs = runs_since_last_keep(cleanup, &kept)?;
    let lines = Some((
        i64::try_from(change.added).unwrap_or(i64::MAX),
        i64::try_from(change.removed).unwrap_or(i64::MAX),
    ));
    let files: Vec<&str> = change.files.iter().map(|(_, path)| path.as_str()).collect();
    if problems.is_empty() {
        // The subject says what changed, as a person reads it in `git log`;
        // the job and the concern are facts for the body.
        let said = message.trim();
        let (first, more) = said.split_once('\n').unwrap_or((said, ""));
        let subject = subject_line(first);
        // A first line that was cut is given whole in the body.
        let whole = match (first == subject, more.trim()) {
            (true, "") => String::new(),
            (true, more) => format!("{more}\n\n"),
            (false, _) => format!("{said}\n\n"),
        };
        let mut text = format!(
            "{subject}\n\n{whole}super-code clean-up of job {}, concern {concern}.\nFiles: {}. \
             Lines: +{} -{}.\n",
            cleanup.place.job,
            files.join(", "),
            change.added,
            change.removed
        );
        if !outside.is_empty() {
            text.push_str(&format!(
                "Outside the job's diff: {}.\n",
                outside.join(", ")
            ));
        }
        text.push_str(&account);
        text.push('\n');
        match git::commit_staged(tree, &text).map_err(failed)? {
            Committed::Done { hash, .. } => {
                git::discard(tree).map_err(failed)?;
                let short = &hash[..hash.len().min(10)];
                let detail = format!("{short}: {subject}");
                let done = Done {
                    lines,
                    ..Done::new("committed", &runs, detail)
                };
                cleanup.record(&step, at, Some(concern), &done)?;
                return Ok(format!(
                    "kept {short}: every must passed and the change keeps to the limits\n"
                ));
            }
            Committed::Refused(output) => {
                problems.push(format!(
                    "the repository's hooks refused the commit:\n{output}"
                ));
            }
        }
    }
    git::discard(tree).map_err(failed)?;
    let detail = problems
        .iter()
        .map(|problem| problem.lines().next().unwrap_or_default())
        .collect::<Vec<_>>()
        .join("; ");
    let done = Done {
        lines,
        ..Done::new("discarded", &runs, detail)
    };
    cleanup.record(&step, at, Some(concern), &done)?;
    Err(refused(format!(
        "super-code discarded the change, and the worktree is back at HEAD:\n{}",
        problems.join("\n")
    )))
}
