//! Provides the person's final choice, to support safe delivery so that only
//! the exact checked commit can reach main or a remote repository.

use std::collections::HashSet;
use std::path::Path;

use super::super::{JobPlace, job_error};
use super::apply::checked_out_in;
use super::prepare::{self, Prepared};
use super::{github, position};
use crate::commands::stdout::print_to_stdout;
use crate::error::Error;
use crate::halt;
use crate::packets::git;
use crate::store::{JobField, Store};

const MAIN: &str = "refs/heads/main";

#[derive(clap::ValueEnum, Clone, Copy, PartialEq, Eq)]
pub(in crate::commands::packets) enum Delivery {
    /// Keep the single local result branch for later
    Keep,
    /// Push the job branch and open a GitHub pull request into main
    Pr,
    /// Open or reuse the GitHub pull request, merge it and clean up
    PrMerge,
    /// Merge into local main and delete the result branch without pushing
    Merge,
}

pub(super) fn question(job: &str, result: &Prepared) -> String {
    if result.local_only {
        return format!(
            "\nReady on {} at {}. Checks used local project files from the start of the job. \
             Only files the job changed are included in the branch.\n\n\
             How would you like to finish job {job}?\n\
             \x20 merge     Recheck with the current files and merge into local main.\n\
             \x20 keep      Keep the local result branch for later.\n\
             Run `super-code packets finish {job} <choice>` after the person chooses.\n",
            result.branch,
            &result.tip[..10]
        );
    }
    format!(
        "\nReady on {} at {}. The result passed its command checks.\n\n\
         How would you like to finish job {job}?\n\
         \x20 pr        Open a GitHub pull request into main.\n\
         \x20 pr-merge  Open the pull request and merge it on GitHub.\n\
         \x20 merge     Merge into local main without pushing.\n\
         \x20 keep      Keep the local result branch for later.\n\
         Run `super-code packets finish {job} <choice>` after the person chooses.\n",
        result.branch,
        &result.tip[..10]
    )
}

fn checked_out(job: &str, result: &Prepared) -> Result<(), Error> {
    let checkout = checked_out_in(&result.top, &result.reference())
        .map_err(|error| job_error(job, &error.to_string()))?;
    if let Some(path) = checkout {
        return Err(job_error(
            job,
            &format!(
                "{} is checked out in {}. Switch away from it before finishing",
                result.branch,
                path.display()
            ),
        ));
    }
    Ok(())
}

fn delete(job: &str, result: &Prepared) -> Result<(), Error> {
    checked_out(job, result)?;
    git::git(
        &result.top,
        &["update-ref", "-d", &result.reference(), &result.tip],
    )
    .map_err(|error| job_error(job, &error.to_string()))?;
    Ok(())
}

/// A manual `packets remove` may not discard the only copy by accident.
pub(in crate::commands::packets) fn remove_result(
    place: &JobPlace,
    store: &Store,
    force: bool,
) -> Result<bool, Error> {
    let steps = store.clean_steps(&place.job)?;
    let Some(result) = Prepared::read(place, store, &steps)? else {
        return Ok(false);
    };
    if result.current().is_none() {
        return Ok(false);
    }
    if !force {
        return Err(job_error(
            &place.job,
            &format!(
                "the result is on {}. Run `super-code packets finish {} <choice>` or use --force to discard it",
                result.branch, place.job
            ),
        ));
    }
    result.check(&place.job)?;
    delete(&place.job, &result)?;
    Ok(true)
}

pub(in crate::commands::packets) fn finish(
    place: &JobPlace,
    store: &Store,
    choice: Delivery,
) -> Result<(), Error> {
    halt::refuse_if_open(store)?;
    if let Some(caller) = halt::calling_run()
        && store.run(Some(caller))?.purpose != crate::commands::start::LEAD
    {
        return Err(job_error(
            &place.job,
            "only the lead may deliver a job after the person chooses",
        ));
    }
    let _lock = place.lock_work(store)?;
    let _checkout = place.checkout_lock(store)?;
    let job = &place.job;
    let steps = store.clean_steps(job)?;
    let prepared = Prepared::read(place, store, &steps)?;
    let Some(result) = prepared.filter(|_| {
        steps
            .iter()
            .any(|s| s.step == "remove" && s.status == "removed")
    }) else {
        return Err(job_error(
            job,
            "no prepared result. Complete validation and cleanup with apply: ask first",
        ));
    };
    let record = store.job(job)?;
    if record.as_ref().is_some_and(|job| job.status == "removed") {
        return Err(job_error(job, "the result was explicitly removed"));
    }
    if let Some(step) = steps.iter().find(|step| step.step == "delivery") {
        let merged = matches!(step.status.as_str(), "merged" | "pr_merged");
        if step.status == "pr" && !matches!(choice, Delivery::Pr | Delivery::PrMerge) {
            return Err(job_error(job, &step.detail));
        }
        if merged || (step.status == "pr" && choice != Delivery::PrMerge) {
            // A crash after recording the merge can interrupt branch removal.
            if merged
                && record.is_none_or(|job| job.status != "finished")
                && result.current().as_deref() == Some(&result.tip)
            {
                delete(job, &result)?;
            }
            store.set_job(job, JobField::Status, &"finished")?;
            return print_to_stdout(&format!("{}\n", step.detail));
        }
    }
    result.check(job)?;
    if result.local_only && matches!(choice, Delivery::Pr | Delivery::PrMerge) {
        return Err(job_error(
            job,
            "the result uses local project files. Choose merge or keep. No files were pushed",
        ));
    }
    if matches!(choice, Delivery::PrMerge | Delivery::Merge) {
        checked_out(job, &result)?;
    }
    let (status, detail) = match choice {
        Delivery::Keep => (
            "kept",
            format!(
                "Kept {} locally. Run `super-code packets finish {job} <choice>` to deliver it later.",
                result.branch
            ),
        ),
        Delivery::Pr | Delivery::PrMerge => {
            let (merged, url) =
                github::deliver(place, store, &result, choice == Delivery::PrMerge)?;
            if merged {
                ("pr_merged", format!("Merged into main on GitHub. {url}"))
            } else {
                (
                    "pr",
                    format!(
                        "Pull request open at {url}. Run `super-code packets finish {job} pr-merge` to merge it later."
                    ),
                )
            }
        }
        Delivery::Merge => {
            merge_local(place, store, &result)?;
            let separately = if result.first
                && checked_out_in(&result.top, MAIN)
                    .map_err(|error| job_error(job, &error.to_string()))?
                    .is_none()
            {
                " Your current branch and files are unchanged. Back up any overlapping edits, then use `git switch --no-overwrite-ignore main` to work with your local project files."
            } else {
                ""
            };
            (
                "merged",
                format!(
                    "Merged {} into local main without pushing.{separately}",
                    &result.tip[..10]
                ),
            )
        }
    };
    if matches!(status, "merged" | "pr_merged") {
        // A successful merge can follow an earlier keep or open PR. Record
        // that retiring this branch is pending even in that case.
        store.set_job(job, JobField::Status, &"awaiting_delivery")?;
    }
    prepare::record(
        place,
        store,
        "delivery",
        position::DELIVERY,
        status,
        &detail,
    )?;
    if matches!(status, "merged" | "pr_merged") {
        delete(job, &result)?;
    }
    store.set_job(job, JobField::Status, &"finished")?;
    print_to_stdout(&format!("{detail}\n"))
}

/// The first merge cannot distinguish untouched project inputs from later
/// edits. Check the proposed checkout before asking Git to track any input.
fn check_first_merge(
    place: &JobPlace,
    store: &Store,
    result: &Prepared,
    tree: &Path,
) -> Result<(), Error> {
    let job = &place.job;
    let failed = |error: git::GitError| job_error(job, &error.to_string());
    let inputs = git::work_tree(tree).map_err(failed)?;
    let edited = git::git(
        tree,
        &[
            "diff",
            "--name-only",
            "--no-renames",
            "--diff-filter=DMT",
            &result.before,
            &inputs,
            "--",
        ],
    )
    .map_err(failed)?;
    if !edited.is_empty() {
        return Err(job_error(
            job,
            &format!(
                "these files changed since the job started. The result is preserved. {edited}"
            ),
        ));
    }
    prepare::check_local(place, store, result, &inputs, &result.before)
}

/// Two jobs started before the first commit can have independent roots.
/// Only join histories created by earlier local deliveries in this project.
fn delivered_roots(place: &JobPlace, store: &Store, main: &str) -> Result<(), Error> {
    let roots = git::git(&place.project, &["rev-list", "--max-parents=0", main])
        .map_err(|error| job_error(&place.job, &error.to_string()))?;
    let mut unknown: HashSet<_> = roots.lines().collect();
    for job in store.jobs()? {
        if Path::new(&job.dir).parent() != place.dir.parent() || job.id == place.job {
            continue;
        }
        let steps = store.clean_steps(&job.id)?;
        if steps
            .iter()
            .any(|step| step.step == "delivery" && step.status == "merged")
            && let Some(root) = Prepared::first_root(&steps)
        {
            unknown.remove(root);
            if unknown.is_empty() {
                return Ok(());
            }
        }
    }
    Err(job_error(
        &place.job,
        "main now has unrelated history. The local result is preserved",
    ))
}

/// When two jobs start before the first commit, the second merge must
/// first track any starter files the job edited or deleted. Otherwise
/// Git can silently leave a deleted file in the checkout.
fn combine(
    place: &JobPlace,
    store: &Store,
    result: &Prepared,
    main: &str,
) -> Result<(String, String), Error> {
    prepare::in_scratch(place, &result.top, main, |tree| {
        let failed = |error: git::GitError| job_error(&place.job, &error.to_string());
        let message = format!("Merge super-code job {} into main", place.job);
        let mut merge = vec!["merge", "-q", "--no-ff", "-m", &message];
        let mut tracking = main.to_owned();
        if result.first && git::git(tree, &["merge-base", main, &result.tip]).is_err() {
            delivered_roots(place, store, main)?;
            let originals =
                git::git(tree, &["ls-tree", "--name-only", &result.before]).map_err(failed)?;
            if originals.is_empty() {
                merge.push("--allow-unrelated-histories");
            } else {
                git::git(
                    tree,
                    &[
                        "merge",
                        "-q",
                        "--no-ff",
                        "--allow-unrelated-histories",
                        "-m",
                        "Track original project files changed by the job",
                        &result.before,
                    ],
                )
                .map_err(failed)?;
                tracking = git::git(tree, &["rev-parse", "HEAD"]).map_err(failed)?;
            }
        }
        merge.push(&result.tip);
        git::git(tree, &merge).map_err(failed)?;
        let merged = git::git(tree, &["rev-parse", "HEAD"]).map_err(failed)?;
        if !result.local_only {
            prepare::check_tree(place, store, &result.top, tree, &result.before)?;
        }
        Ok((tracking, merged))
    })
}

/// Fast-forward the real checkout only after integration succeeds in a
/// disposable worktree. Never stash, reset or switch the user's branch.
fn merge_local(place: &JobPlace, store: &Store, result: &Prepared) -> Result<(), Error> {
    let top = &result.top;
    let job = &place.job;
    let failed = |error: git::GitError| {
        job_error(
            job,
            &format!(
                "could not merge into local main. {} is safe. {}",
                result.branch, error.reason
            ),
        )
    };
    let current = git::git(top, &["rev-parse", "--verify", "-q", MAIN]).ok();
    let before = current.as_deref().unwrap_or("");
    // A retry after the merge but before recording its outcome.
    if !before.is_empty()
        && git::git(top, &["merge-base", "--is-ancestor", &result.tip, before]).is_ok()
    {
        return Ok(());
    }
    let (tracking, tip) = if before.is_empty() && result.local_only {
        (result.before.clone(), result.tip.clone())
    } else if before.is_empty()
        || git::git(top, &["merge-base", "--is-ancestor", before, &result.tip]).is_ok()
    {
        (before.to_owned(), result.tip.clone())
    } else {
        combine(place, store, result, before)?
    };
    let checkout = checked_out_in(top, MAIN).map_err(failed)?;
    if result.local_only {
        let tree = checkout.as_deref().unwrap_or(top);
        let candidate = Prepared {
            tip: tip.clone(),
            ..result.clone()
        };
        check_first_merge(place, store, &candidate, tree)?;
    }
    if let Some(tree) = checkout {
        // Compare against the combined history. A file already added
        // identically by another job is not new to this checkout.
        protect_new_files(job, &tree, &tracking, &tip)?;
        if git::git(&tree, &["symbolic-ref", "-q", "HEAD"]).map_err(failed)? != MAIN {
            return Err(job_error(
                job,
                "the checked-out branch changed. Retry the merge",
            ));
        }
        if tracking != before {
            // A two-tree merge carries unrelated index entries forward and
            // refuses a conflicting staged version of any original file.
            let old = if before.is_empty() {
                git::git(&tree, &["mktree"]).map_err(failed)?
            } else {
                before.to_owned()
            };
            git::git(&tree, &["read-tree", "-m", &old, &tracking]).map_err(failed)?;
            git::git(&tree, &["update-ref", MAIN, &tracking, before]).map_err(failed)?;
        }
        git::git(
            &tree,
            &[
                "-c",
                "merge.autoStash=false",
                "merge",
                "-q",
                "--ff-only",
                "--no-overwrite-ignore",
                &tip,
            ],
        )
        .map_err(failed)?;
    } else {
        git::git(top, &["update-ref", MAIN, &tip, before]).map_err(failed)?;
    }
    git::git(top, &["merge-base", "--is-ancestor", &result.tip, MAIN]).map_err(failed)?;
    Ok(())
}

/// Git's first merge on an unborn branch can replace even ignored files.
fn protect_new_files(job: &str, tree: &Path, before: &str, tip: &str) -> Result<(), Error> {
    let paths = if before.is_empty() {
        git::git_raw(tree, &["ls-tree", "-r", "--name-only", "-z", tip])
    } else {
        git::git_raw(
            tree,
            &[
                "diff",
                "--no-renames",
                "--name-only",
                "--diff-filter=A",
                "-z",
                before,
                tip,
            ],
        )
    }
    .map_err(|error| job_error(job, &error.to_string()))?;
    for bytes in paths
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
    {
        use std::os::unix::ffi::OsStrExt;
        let path = tree.join(std::ffi::OsStr::from_bytes(bytes));
        if path.symlink_metadata().is_ok() {
            return Err(job_error(
                job,
                &format!(
                    "{} already exists. Move it aside and retry the merge. The result is preserved",
                    path.display()
                ),
            ));
        }
    }
    Ok(())
}
