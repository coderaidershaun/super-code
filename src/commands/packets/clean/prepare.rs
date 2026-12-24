//! Provides a checked result branch built from the job's changes, to support delivery
//! so that a private snapshot of uncommitted work never enters published history.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::super::merge::{project_in, started, worktree_failed};
use super::super::{JobPlace, artefacts, job_error, packets_of};
use super::{Cleaned, Cleanup, Done, Gate, REPORT_FILE, delivery, ends, position, report, undone};
use crate::error::Error;
use crate::packets::{git, scratch_path};
use crate::store::{CleanStep, JobField, NewCleanStep, Store};

const LOCAL: &str = "prepared_local";
const FIRST: &str = "prepared_first";

/// The immutable range recorded before removing any private worktree.
#[derive(Clone)]
pub(super) struct Prepared {
    pub(super) top: PathBuf,
    pub(super) branch: String,
    pub(super) before: String,
    pub(super) tip: String,
    pub(super) local_only: bool,
    pub(super) first: bool,
}

impl Prepared {
    pub(super) fn first_root(steps: &[CleanStep]) -> Option<&str> {
        let step = steps.iter().find(|step| step.step == "prepare")?;
        let (root, _) = step.detail.split_once("..")?;
        matches!(step.status.as_str(), LOCAL | FIRST).then_some(root)
    }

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
            local_only: step.status == LOCAL,
            first: Self::first_root(steps).is_some(),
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

fn check_failures(
    place: &JobPlace,
    store: &Store,
    top: &Path,
    tree: &Path,
    base: &str,
) -> Result<Vec<String>, Error> {
    let packets = packets_of(place, store)?;
    let lock = crate::commands::run::Checkpoint::lock(tree)?;
    let gate = Gate::of(store, &packets, base, lock)?;
    let project = project_in(tree, place, top);
    gate.failures(&project)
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
    let failures = check_failures(place, store, top, tree, base)?;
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

fn starting_commit(cleanup: &Cleanup<'_>, range: &str) -> Result<(String, bool), Error> {
    let top = &cleanup.top;
    let parent = format!("{}^", cleanup.base);
    let has_parent = git::git(top, &["rev-parse", "--verify", "-q", &parent]).is_ok();
    for name in ["refs/heads/main", "refs/remotes/origin/main", &parent] {
        // Another first job may already have created a partial main.
        if !has_parent && name == "refs/heads/main" {
            continue;
        }
        if let Ok(hash) = git::git(top, &["rev-parse", "--verify", "-q", name]) {
            return Ok((hash, false));
        }
    }
    // A first job needs the old versions of files it edits or deletes.
    // Include intermediate cleanup edits even if a later commit undoes them.
    let failed = |error| worktree_failed(cleanup.store, &error);
    let names = |args: &[&str]| {
        String::from_utf8(git::git_raw(&cleanup.tree, args).map_err(failed)?).map_err(|_| {
            job_error(
                &cleanup.place.job,
                "cannot prepare a first commit with non-UTF-8 paths",
            )
        })
    };
    let changed = names(&[
        "log",
        "--format=",
        "--name-only",
        "--no-renames",
        "-z",
        range,
        "--",
    ])?;
    let touched: HashSet<_> = changed.split_terminator('\0').collect();
    let original = names(&["ls-tree", "-r", "--name-only", "-z", &cleanup.base])?;
    let inputs: Vec<_> = original
        .split_terminator('\0')
        .filter(|name| touched.contains(name))
        .collect();
    let tree = git::selected_tree(top, &cleanup.base, &inputs).map_err(failed)?;
    let root =
        git::git(top, &["commit-tree", &tree, "-m", "Initialize project"]).map_err(failed)?;
    Ok((root, true))
}

/// Check a local first job with the project's other files present but
/// untracked. Failed checks may leave output, so always start fresh here.
pub(super) fn check_local(
    place: &JobPlace,
    store: &Store,
    result: &Prepared,
    inputs: &str,
    base: &str,
) -> Result<(), Error> {
    in_scratch(place, &result.top, &result.tip, |tree| {
        let failed = |error: git::GitError| job_error(&place.job, &error.to_string());
        git::git(tree, &["read-tree", "--reset", "-u", inputs]).map_err(failed)?;
        git::git(
            tree,
            &["read-tree", "-m", "-u", &result.before, &result.tip],
        )
        .map_err(failed)?;
        git::git(tree, &["read-tree", "--reset", &result.tip]).map_err(failed)?;
        let failures = check_failures(place, store, &result.top, tree, base)?;
        if failures.is_empty() {
            return Ok(());
        }
        Err(job_error(
            &place.job,
            &format!(
                "the result failed checks with local project files. The work is preserved. {}",
                failures.join("\n")
            ),
        ))
    })
}

/// A checked branch can still be blocked by late edits in a worktree.
/// Keep the latest failure until preparation and removal both succeed.
fn tracked(
    place: &JobPlace,
    store: &Store,
    result: Result<Cleaned, Error>,
) -> Result<Cleaned, Error> {
    let save = |status, detail| {
        record(
            place,
            store,
            "prepare-error",
            position::PREPARE,
            status,
            detail,
        )
    };
    if let Err(error) = &result {
        save("failed", &error.to_string())?;
    } else if store
        .clean_steps(&place.job)?
        .iter()
        .any(|step| step.step == "prepare-error" && step.status == "failed")
    {
        save("resolved", "")?;
    }
    result
}

pub(super) fn attempt(cleanup: &Cleanup<'_>) -> Result<Cleaned, Error> {
    tracked(cleanup.place, cleanup.store, prepare(cleanup))
}

/// Replay only the validated and accepted commits, never the snapshot
/// itself. Do not ask a resolver to blend private edits into this history.
fn prepare(cleanup: &Cleanup<'_>) -> Result<Cleaned, Error> {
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
    let range = format!("{}..HEAD", cleanup.base);
    let (before, first) = starting_commit(cleanup, &range)?;
    let commits = git::git(&cleanup.tree, &["rev-list", "--reverse", &range])
        .map_err(|error| worktree_failed(store, &error))?;
    let picked: Vec<String> = commits.lines().map(str::to_owned).collect();
    let (tip, local_only) = in_scratch(place, top, &before, |tree| {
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
        if first {
            let originals = git::git(tree, &["ls-tree", "--name-only", &before])
                .map_err(|error| worktree_failed(store, &error))?;
            let local = !originals.is_empty()
                || !check_failures(place, store, top, tree, &cleanup.base)?.is_empty();
            return Ok((tip, local));
        }
        check_tree(place, store, top, tree, &cleanup.base)?;
        Ok((tip, false))
    })?;
    if local_only {
        let result = Prepared {
            top: top.clone(),
            branch: format!("super-code/{job}/result"),
            before: before.clone(),
            tip: tip.clone(),
            local_only,
            first,
        };
        check_local(place, store, &result, &cleanup.base, &cleanup.base)?;
    }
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
        &Done::new(
            if local_only {
                LOCAL
            } else if first {
                FIRST
            } else {
                "prepared"
            },
            &[],
            format!("{before}..{tip}"),
        ),
    )?;
    let mut cleaned = finish(place, store, &store.clean_steps(job)?)?;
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
    let steps = store.clean_steps(&place.job)?;
    if !steps.iter().any(|step| step.step == "prepare") {
        return Ok(None);
    }
    let pending = store
        .job(&place.job)?
        .is_some_and(|job| job.status == "cleaning");
    let result = finish(place, store, &steps);
    if pending {
        tracked(place, store, result).map(Some)
    } else {
        result.map(Some)
    }
}

fn finish(place: &JobPlace, store: &Store, steps: &[CleanStep]) -> Result<Cleaned, Error> {
    let job = &place.job;
    let result = Prepared::read(place, store, steps)?
        .ok_or_else(|| job_error(job, "missing delivery record"))?;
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
    Ok(Cleaned {
        undone: String::new(),
        report,
        replayed: ends::Replayed::none(),
        prepared: true,
    })
}
