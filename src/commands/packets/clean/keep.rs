//! Provides the cleanup plan and acceptance checks, to support agent-led reviews so that the
//! CLI decides which changes to commit.

use std::path::Path;

use super::super::merge::{project_in, worktree_failed};
use super::super::validated::subject_line;
use super::{Cleanup, Done, Outcome, orchestrate, position, testing};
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
    let owner = halt::calling_run();
    Checkpoint::cleanup(&cleanup.folder, job, &sessions, owner)?;
    if let Some(run) = owner {
        crate::commands::run::step_work(&sessions, run).require_resolved()?;
    }
    let status = cleanup.store.job(job)?.map(|job| job.status);
    if status.as_deref() != Some("cleaning") {
        return Err(refused(format!("job {job} is not being cleaned up")));
    }
    recover(cleanup)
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

    let ended: Vec<String> = cleanup
        .store
        .clean_steps(&cleanup.place.job)?
        .into_iter()
        .map(|step| step.step)
        .collect();
    let mut skipped = Vec::new();
    for (at, concern) in cleanup.settings.concerns.iter().enumerate() {
        let step = format!("concern:{}", concern.title);
        if concerns.is_none_or(|applied| applied.contains(&concern.title))
            || cleanup.settings.required.contains(&concern.title)
            || ended.contains(&step)
        {
            continue;
        }
        let done = Done::new("not-applicable", &[], plan.to_owned());
        let at = position::CONCERN + i64::try_from(at).unwrap_or(0);
        cleanup.record(&step, at, Some(&concern.title), &done)?;
        skipped.push(concern.title.as_str());
    }
    let mut text = String::from("plan recorded");
    if !cleanup.settings.required.is_empty() {
        text.push_str(&format!(
            ". Always required: {}",
            cleanup.settings.required.join(", ")
        ));
    }
    if !skipped.is_empty() {
        text.push_str(&format!("; not applicable: {}", skipped.join(", ")));
    }
    Ok(format!("{text}\n"))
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
    let runs = orchestrate::evidence(cleanup, concern, outcome, reason)?;
    let done = Done::new(outcome.as_str(), &runs, reason.to_owned());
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
    let failures = cleanup.gate.failures(&project)?;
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
    // A check can itself stage output. Only the input to the limits and
    // musts is eligible, including when resuming after a failed store write.
    let approved = git::git(tree, &["write-tree"]).map_err(failed)?;
    let parent = git::git(tree, &["rev-parse", "HEAD"]).map_err(failed)?;
    let (mut problems, account) = problems(cleanup, &change, outside)?;
    let branch = format!("refs/heads/super-code/{}/merged", cleanup.place.job);
    if git::git(tree, &["rev-parse", "HEAD"]).map_err(failed)? != parent
        || git::git(tree, &["symbolic-ref", "-q", "HEAD"]).map_err(failed)? != branch
    {
        return Err(refused(
            "the merged branch moved during the checks".to_owned(),
        ));
    }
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
        let mut pending = PendingKeep {
            validated: cleanup.validated.clone(),
            parent,
            tree: approved,
            message: text,
            hash: None,
            number,
            concern: concern.to_owned(),
            runs: runs.clone(),
            lines,
        };
        git::git(tree, &["read-tree", "--reset", "-u", &pending.tree]).map_err(failed)?;
        pending.save(cleanup)?;
        match git::commit_staged(tree, &pending.message).map_err(failed)? {
            Committed::Done { hash, .. } => {
                pending.hash = Some(hash.clone());
                pending.save(cleanup)?;
                let short = &hash[..hash.len().min(10)];
                pending.accept(cleanup, true)?;
                return Ok(format!(
                    "kept {short}: every must passed and the change keeps to the limits\n"
                ));
            }
            Committed::Refused(output) => {
                PendingKeep::forget(cleanup)?;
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

/// Git and the run store cannot share a transaction. Write the approved tree
/// before commit, then save the resulting ID before attempting the store write.
#[derive(serde::Serialize, serde::Deserialize)]
struct PendingKeep {
    validated: String,
    parent: String,
    tree: String,
    message: String,
    hash: Option<String>,
    number: usize,
    concern: String,
    runs: Vec<i64>,
    lines: Option<(i64, i64)>,
}

const PENDING: &str = "pending-keep.json";

impl PendingKeep {
    fn save(&self, cleanup: &Cleanup<'_>) -> Result<(), Error> {
        crate::commands::run::save_record(&cleanup.folder.join(PENDING), self)
    }

    fn forget(cleanup: &Cleanup<'_>) -> Result<(), Error> {
        let path = cleanup.folder.join(PENDING);
        std::fs::remove_file(&path).map_err(|source| Error::Io { path, source })
    }

    fn accept(&self, cleanup: &Cleanup<'_>, fresh: bool) -> Result<(), Error> {
        let tree = &cleanup.tree;
        let failed = |error| worktree_failed(cleanup.store, &error);
        let git = |args: &[&str]| git::git(tree, args).map_err(failed);
        let mismatch = || {
            refused("the merged branch does not match the pending clean-up commit. Preserve the checkout and inspect its history".to_owned())
        };
        let branch = format!("refs/heads/super-code/{}/merged", cleanup.place.job);
        if cleanup.validated != self.validated || git(&["symbolic-ref", "-q", "HEAD"])? != branch {
            return Err(mismatch());
        }
        let head = git(&["rev-parse", "HEAD"])?;
        let restored = || -> Result<bool, Error> {
            Ok(git(&["write-tree"])? == self.tree
                && git::work_tree(tree).map_err(failed)? == self.tree)
        };
        if head == self.parent && (self.hash.is_none() || restored()?) {
            // Either nothing landed, or rollback restored the original edit
            // and a crash prevented removal of the journal.
            return Self::forget(cleanup);
        }
        let identified = match &self.hash {
            Some(hash) => &head == hash,
            None => git(&["show", "-s", "--format=%B", "HEAD"])? == self.message.trim(),
        };
        if !identified || git(&["show", "-s", "--format=%P", "HEAD"])? != self.parent {
            return Err(mismatch());
        }
        let dirty = !git(&["status", "--porcelain"])?.is_empty();
        let changed = git(&["rev-parse", "HEAD^{tree}"])? != self.tree;
        if !fresh && dirty && !(changed && restored()?) {
            // Never overwrite edits made since a lost acknowledgement.
            return Err(mismatch());
        }
        if dirty || changed {
            // A hook can stage a new path and report success. Rewind only
            // our own commit, restoring the input to the checks for retry.
            git::discard(tree).map_err(failed)?;
            git(&["read-tree", "--reset", "-u", &self.tree])?;
            let name = format!("checked-keep-{}-{head}.patch", self.number);
            let patch = cleanup.save_patch(tree, &self.parent, &name)?;
            git(&["update-ref", &branch, &self.parent, &head])?;
            Self::forget(cleanup)?;
            return Err(refused(format!(
                "a hook changed the checked tree. The change was not kept. Checked edits restored and saved at {}. Inspect the hooks and retry `super-code clean keep`",
                patch.display()
            )));
        }
        self.record(cleanup, &head)
    }

    fn record(&self, cleanup: &Cleanup<'_>, hash: &str) -> Result<(), Error> {
        let step = format!("keep-{}", self.number);
        let at = position::KEEP + i64::try_from(self.number).unwrap_or(0);
        let subject = self.message.lines().next().unwrap_or_default();
        let done = Done {
            status: "committed",
            lines: self.lines,
            runs: self.runs.clone(),
            detail: format!("{:.10}: {subject}", hash),
        };
        // A failed acknowledgement can leave the original row in place.
        // Never replace a different judgement with the same step number.
        let steps = cleanup.store.clean_steps(&cleanup.place.job)?;
        if let Some(saved) = steps.iter().find(|s| s.step == step) {
            if saved.status != done.status
                || saved.detail != done.detail
                || saved.purpose.as_ref() != Some(&self.concern)
                || saved.runs != done.runs
                || saved.added.zip(saved.removed) != done.lines
                || saved.position != at
            {
                return Err(refused(format!(
                    "the recorded {step} differs from the pending clean-up commit"
                )));
            }
        } else {
            cleanup.record(&step, at, Some(&self.concern), &done)?;
        }
        Self::forget(cleanup)
    }
}

pub(super) fn recover(cleanup: &Cleanup<'_>) -> Result<(), Error> {
    let path = cleanup.folder.join(PENDING);
    let Some(pending) = crate::commands::run::read_record::<PendingKeep>(&path)? else {
        return Ok(());
    };
    pending.accept(cleanup, false)
}
