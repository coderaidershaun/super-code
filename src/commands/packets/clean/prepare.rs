//! Provides a checked result branch built from the job's changes, to support delivery
//! so that a private snapshot of uncommitted work never enters published history.

use std::fs;
use std::path::{Path, PathBuf};

use super::super::merge::{project_in, started, worktree_failed};
use super::super::{JobPlace, artefacts, job_error, packets_of};
use super::{Cleaned, Cleanup, Done, Gate, REPORT_FILE, delivery, ends, position, report, undone};
use crate::error::Error;
use crate::packets::{VALIDATION_FILE, file_hash, git, scratch_path};
use crate::store::{CleanStep, JobField, NewCleanStep, Store};

/// The immutable range recorded before removing any private worktree.
pub(super) struct Prepared {
    pub(super) top: PathBuf,
    pub(super) branch: String,
    pub(super) before: String,
    pub(super) tip: String,
}

impl Prepared {
    pub(super) fn read(
        place: &JobPlace,
        store: &Store,
        steps: &[CleanStep],
    ) -> Result<Option<Self>, Error> {
        let Some(step) = steps.iter().find(|step| step.step == "prepare") else {
            return Ok(None);
        };
        let valid = |hash: &str| {
            matches!(hash.len(), 40 | 64) && hash.bytes().all(|b| b.is_ascii_hexdigit())
        };
        let Some((before, tip)) = step
            .detail
            .split_once("..")
            .filter(|(a, b)| valid(a) && valid(b))
        else {
            return Err(job_error(&place.job, "the delivery record is damaged"));
        };
        let (_, top) = started(place, store)?;
        Ok(Some(Self {
            top,
            branch: format!("super-code/{}/result", place.job),
            before: before.to_owned(),
            tip: tip.to_owned(),
        }))
    }

    pub(super) fn reference(&self) -> String {
        format!("refs/heads/{}", self.branch)
    }

    pub(super) fn current(&self) -> Option<String> {
        git::git(
            &self.top,
            &["rev-parse", "--verify", "-q", &self.reference()],
        )
        .ok()
    }

    pub(super) fn check(&self, job: &str) -> Result<(), Error> {
        if self.current().as_deref() != Some(&self.tip) {
            return Err(job_error(
                job,
                &format!(
                    "{} moved or is missing. Expected the checked commit {}. No changes made",
                    self.branch, self.tip
                ),
            ));
        }
        Ok(())
    }
}

/// A worker cannot bypass the cleanup gate by committing directly.
pub(super) fn account_for_commits(cleanup: &Cleanup<'_>) -> Result<(), Error> {
    let place = cleanup.place;
    let store = cleanup.store;
    let steps = store.clean_steps(&place.job)?;
    let expected = steps
        .iter()
        .filter(|s| s.step.starts_with("keep-") && s.status == "committed")
        .map(|s| s.detail.split(':').next().unwrap_or_default());
    let range = format!("{}..HEAD", cleanup.validated);
    let commits = git::git(&cleanup.tree, &["rev-list", "--reverse", &range])
        .map_err(|error| worktree_failed(store, &error))?;
    if !git::is_merged(&cleanup.tree, &cleanup.validated)
        || !commits.lines().map(|id| &id[..10]).eq(expected)
    {
        return Err(job_error(
            &place.job,
            "the merged branch has unrecorded commits. Resolve them before retrying cleanup",
        ));
    }
    artefacts::included(place, store, &cleanup.top, &cleanup.tree, "merged")
}

/// Run in a fresh detached checkout, even on a new repository. A failing
/// command leaves the original branches and the person's index intact.
pub(super) fn in_scratch<T>(
    place: &JobPlace,
    top: &Path,
    start: &str,
    work: impl FnOnce(&Path) -> Result<T, Error>,
) -> Result<T, Error> {
    let path = scratch_path("delivery");
    let name = path.display().to_string();
    let failed = |error: git::GitError| job_error(&place.job, &error.to_string());
    git::git(top, &["worktree", "add", "-q", "--detach", &name, start]).map_err(failed)?;
    let result = work(&path);
    git::git(top, &["worktree", "remove", "--force", &name]).map_err(failed)?;
    result
}

/// Recheck the actual delivery tree. Its contents may differ from the one
/// used by the workers if main moved, or the original tree held local edits.
pub(super) fn check_tree(
    place: &JobPlace,
    store: &Store,
    top: &Path,
    tree: &Path,
    base: &str,
) -> Result<(), Error> {
    let packets = packets_of(place, store)?;
    for packet in &packets {
        let path = Path::new(&packet.dir).join(VALIDATION_FILE);
        if packet.validation_hash.as_deref() != Some(&file_hash(&path)) {
            return Err(job_error(
                &place.job,
                &format!("{} changed after validation", path.display()),
            ));
        }
    }
    let lock = crate::commands::run::Checkpoint::lock(tree)?;
    let gate = Gate::of(store, &packets, base, lock)?;
    let project = project_in(tree, place, top);
    let failures = gate.failures(store, &project)?;
    if !failures.is_empty() {
        return Err(job_error(
            &place.job,
            &format!(
                "the result failed checks without private working files. The work is preserved. {}",
                failures.join("\n")
            ),
        ));
    }
    Ok(())
}

fn starting_commit(cleanup: &Cleanup<'_>) -> Result<String, Error> {
    let top = &cleanup.top;
    let parent = format!("{}^", cleanup.base);
    for name in ["refs/heads/main", "refs/remotes/origin/main", &parent] {
        if let Ok(hash) = git::git(top, &["rev-parse", "--verify", "-q", name]) {
            return Ok(hash);
        }
    }
    // The first job may have no initial commit. An empty parent avoids
    // adding files that were present when git was initialized.
    let failed = |error| worktree_failed(cleanup.store, &error);
    let empty = git::git(top, &["mktree"]).map_err(failed)?;
    git::git(top, &["commit-tree", &empty, "-m", "Initialize project"]).map_err(failed)
}

/// Replay only the validated and accepted commits, never the snapshot
/// itself. Do not ask a resolver to blend private edits into this history.
pub(super) fn prepare(cleanup: &Cleanup<'_>) -> Result<Cleaned, Error> {
    let place = cleanup.place;
    let job = &place.job;
    let store = cleanup.store;
    let top = &cleanup.top;
    let result = format!("refs/heads/super-code/{job}/result");
    if git::git(top, &["rev-parse", "--verify", "-q", &result]).is_ok() {
        return Err(job_error(
            job,
            &format!("the result branch already exists at {result}"),
        ));
    }
    let before = starting_commit(cleanup)?;
    let range = format!("{}..HEAD", cleanup.base);
    let commits = git::git(&cleanup.tree, &["rev-list", "--reverse", &range])
        .map_err(|error| worktree_failed(store, &error))?;
    let picked: Vec<String> = commits.lines().map(str::to_owned).collect();
    let tip = in_scratch(place, top, &before, |tree| {
        for commit in &picked {
            if let Err(error) = git::git(
                tree,
                &[
                    "cherry-pick",
                    "--allow-empty",
                    "--keep-redundant-commits",
                    commit,
                ],
            ) {
                let files =
                    git::git(tree, &["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default();
                let problem = if files.is_empty() {
                    error.reason
                } else {
                    format!("conflict in {}", files.replace('\n', ", "))
                };
                return Err(job_error(
                    job,
                    &format!(
                        "cannot replay the checked change ({problem}). Work is safe on super-code/{job}/merged. Resolve the conflict on main and retry `super-code clean {job}`"
                    ),
                ));
            }
        }
        let tip = git::git(tree, &["rev-parse", "HEAD"])
            .map_err(|error| worktree_failed(store, &error))?;
        check_tree(place, store, top, tree, &cleanup.base)?;
        Ok(tip)
    })?;
    ends::note_replayed(cleanup, &picked, &before, &tip);
    let replayed = ends::Replayed::of(cleanup);
    let undone = undone::section(cleanup, undone::in_the_result(cleanup))?;
    let report = replayed.named(&report::report(cleanup)?);
    let path = place.dir.join(REPORT_FILE);
    fs::write(&path, format!("{undone}{report}")).map_err(|source| Error::Io { path, source })?;
    // Record before creating the branch. A crash at any subsequent point
    // can resume without re-running a worker, paying again or guessing a SHA.
    cleanup.record(
        "prepare",
        position::PREPARE,
        None,
        &Done::new("prepared", &[], format!("{before}..{tip}")),
    )?;
    let mut cleaned =
        resume(place, store)?.ok_or_else(|| job_error(job, "missing delivery record"))?;
    cleaned.report = cleaned
        .report
        .strip_prefix(&undone)
        .unwrap_or(&cleaned.report)
        .to_owned();
    cleaned.undone = undone;
    cleaned.replayed = replayed;
    Ok(cleaned)
}

pub(super) fn record(
    place: &JobPlace,
    store: &Store,
    step: &str,
    position: i64,
    status: &str,
    detail: &str,
) -> Result<(), Error> {
    store.set_clean_step(&NewCleanStep {
        job: &place.job,
        step,
        position,
        status,
        purpose: None,
        runs: &[],
        detail,
        added: None,
        removed: None,
    })
}

/// Resume after a crash or show the last report. A job for which a choice
/// has already been made should never ask the same question again.
pub(super) fn resume(place: &JobPlace, store: &Store) -> Result<Option<Cleaned>, Error> {
    let job = &place.job;
    let steps = store.clean_steps(job)?;
    let Some(result) = Prepared::read(place, store, &steps)? else {
        return Ok(None);
    };
    if store.job(job)?.is_some_and(|job| job.status == "removed") {
        return Err(job_error(job, "the result was explicitly removed"));
    }
    let path = place.dir.join(REPORT_FILE);
    let mut report = fs::read_to_string(&path).map_err(|source| Error::Io { path, source })?;
    let removed = steps
        .iter()
        .find(|s| s.step == "remove" && s.status == "removed");
    let done = steps.iter().find(|s| s.step == "delivery");
    let detail = match removed {
        Some(step) => step.detail.clone(),
        None => {
            store.close_abandoned_runs()?;
            if let Some(run) = store
                .sessions(job)?
                .iter()
                .find(|r| crate::commands::run::active_other(r))
            {
                return Err(job_error(
                    job,
                    &format!(
                        "run {} is still working. Retry cleanup when it ends",
                        run.run
                    ),
                ));
            }
            if result.current().is_none() {
                git::git(
                    &result.top,
                    &["update-ref", &result.reference(), &result.tip, ""],
                )
                .map_err(|error| job_error(job, &error.to_string()))?;
            }
            result.check(job)?;
            let (trees, branches) = artefacts::remove(place, store, &result.top, false)?;
            let detail =
                format!("Removed {trees} temporary worktree(s) and {branches} branch(es).");
            record(place, store, "remove", position::REMOVE, "removed", &detail)?;
            detail
        }
    };
    report.push_str(&format!("{detail}\n"));
    if let Some((head, target)) = steps
        .iter()
        .find(|s| s.step == "push")
        .and_then(|s| s.detail.split_once(' '))
    {
        report.push_str(&format!(
            "Pushed {} to {head} on {target}.\n",
            &result.tip[..10]
        ));
    }
    if let Some(done) = done {
        report.push_str(&format!("{}\n", done.detail));
    } else {
        result.check(job)?;
        store.set_job(job, JobField::Status, &"awaiting_delivery")?;
        report.push_str(&delivery::question(job, &result));
    }
    Ok(Some(Cleaned {
        undone: String::new(),
        report,
        replayed: ends::Replayed::none(),
        prepared: true,
    }))
}
