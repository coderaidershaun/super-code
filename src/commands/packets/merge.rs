//! Provides packet merging and worktree removal, to support delivery so that the lead can
//! validate a combined result before retiring its branches.

use std::fs;
use std::path::{Path, PathBuf};

use super::super::stdout::print_to_stdout;
use super::{JobPlace, job_error, packets_of};
use crate::error::Error;
use crate::halt;
use crate::packets::git::{self, GitError, Merged};
use crate::store::{JobField, JobRecord, PacketRecord, Store};

/// The new files the merge left out as cache or build output, one
/// `left_out packet=<id> file=<path>` line each, in the job folder.
pub(super) const LEFT_OUT_FILE: &str = "merge-left-out.txt";
/// Packet statuses whose work goes into the merge.
pub(super) const FINISHED: [&str; 2] = ["done", "done_with_shortfalls"];

/// The job's record and the top of its repository, once it has started.
pub(super) fn started(place: &JobPlace, store: &Store) -> Result<(JobRecord, PathBuf), Error> {
    let job = store.job(&place.job)?;
    let Some(job) = job.filter(|job| job.base.is_some()) else {
        return Err(job_error(&place.job, "it has not started"));
    };
    let top = git::top(&place.project).map_err(|error| worktree_failed(store, &error))?;
    Ok((job, top))
}

/// The project's folder in the merged worktree: where the checks run, as
/// they ran in each orchestrator's worktree. It is the worktree itself
/// unless the project is a folder inside a larger repository.
pub(super) fn project_in(merged: &Path, place: &JobPlace, top: &Path) -> PathBuf {
    match place.project.strip_prefix(top) {
        Ok(inside) => merged.join(inside),
        Err(_) => merged.to_path_buf(),
    }
}

pub(super) fn worktree_failed(store: &Store, error: &GitError) -> Error {
    halt::raise(store, "worktree-failed", &error.to_string())
}

fn refuse_while_working(
    place: &JobPlace,
    store: &Store,
    packets: &[PacketRecord],
) -> Result<(), Error> {
    store.close_abandoned_runs()?;
    let sessions = store.sessions(&place.job)?;
    let mut working = Vec::new();
    for packet in packets {
        if super::launch::is_working(&sessions, packet) {
            working.push(packet.id.as_str());
        }
    }
    if working.is_empty() {
        return super::super::run::require_idle(store, &place.job);
    }
    Err(job_error(
        &place.job,
        &format!(
            "{} still at work; run `super-code packets wait {}`",
            working.join(", "),
            place.job
        ),
    ))
}

/// The files of the merged tree that still hold conflict markers.
fn marked_files(tree: &Path) -> Vec<String> {
    let staged = git::git(tree, &["diff", "--cached", "--name-only"]).unwrap_or_default();
    staged
        .lines()
        .filter(|file| {
            fs::read_to_string(tree.join(file)).is_ok_and(|text| text.contains("<<<<<<< "))
        })
        .map(str::to_owned)
        .collect()
}

/// An interrupted agent can still own unstaged changes or a conflict
/// index. Reopening its workflow is the only safe default.
fn refuse_pending(place: &JobPlace) -> Result<(), Error> {
    for (folder, command) in [("verify", "packets verify"), ("clean", "clean")] {
        if crate::commands::run::Checkpoint::read(&place.dir.join(folder))?.is_some()
            || place.dir.join(folder).join(super::clean::REPLAY).exists()
        {
            return Err(job_error(
                &place.job,
                &format!(
                    "an interrupted step still owns its checkout. Continue with `super-code {command} {}`",
                    place.job
                ),
            ));
        }
    }
    Ok(())
}

/// # Errors
/// [`Error::Job`] while a packet works or a conflict is open, the halt
/// `worktree-failed`, and the errors of the store and of stdout.
pub(super) fn merge(place: &JobPlace, store: &Store, resume: bool) -> Result<(), Error> {
    let _lock = place.lock()?;
    halt::refuse_if_open(store)?;
    refuse_pending(place)?;
    if store
        .job(&place.job)?
        .is_some_and(|j| j.status == "stopped")
    {
        return Err(job_error(
            &place.job,
            "the job was stopped. Its work is kept",
        ));
    }
    let packets = packets_of(place, store)?;
    refuse_while_working(place, store, &packets)?;
    if let Some(packet) = packets
        .iter()
        .find(|p| matches!(p.status.as_str(), "paused" | "stopped" | "blocked"))
    {
        return Err(job_error(
            &place.job,
            &format!(
                "{} is {}. Run `super-code packets wait {}` for its status and recovery instructions",
                packet.id, packet.status, place.job
            ),
        ));
    }
    if store.validated_commit(&place.job)?.is_some() {
        // The job's branch now holds the validated commit and the clean-up:
        // the orchestrators' branches merged on top would be work nobody
        // verified, and the job could then be neither verified nor applied.
        return Err(job_error(
            &place.job,
            &format!(
                "it is verified and committed already; run `super-code clean {}` to resume its \
                 clean-up",
                place.job
            ),
        ));
    }
    let (job, top) = started(place, store)?;
    let failed = |error: GitError| worktree_failed(store, &error);
    let merged = git::trees_root(&top).join(&place.job).join("merged");
    let base = job.base.clone().unwrap_or_default();
    super::artefacts::open(place, store, &top, &merged, "merged", &base)?;
    let merging = git::git(&merged, &["rev-parse", "-q", "--verify", "MERGE_HEAD"]).is_ok();
    match (merging, resume) {
        (true, false) => {
            return Err(job_error(
                &place.job,
                &format!(
                    "a merge in {} has conflicts; resolve them, then run `super-code packets merge {} --continue`",
                    merged.display(),
                    place.job
                ),
            ));
        }
        (true, true) => {
            git::git(&merged, &["add", "-A"]).map_err(failed)?;
            let marked = marked_files(&merged);
            if !marked.is_empty() {
                print_to_stdout(&(marked.join("\n") + "\n"))?;
                return Err(job_error(
                    &place.job,
                    "the files above still hold conflict markers",
                ));
            }
            git::git(&merged, &["commit", "-q", "--no-verify", "--no-edit"]).map_err(failed)?;
        }
        (false, _) => {}
    }
    let mut taken = Vec::new();
    let never = crate::config::orchestration::never_of(&place.project);
    let mut left_out = String::new();
    for packet in packets
        .iter()
        .filter(|packet| FINISHED.contains(&packet.status.as_str()))
    {
        let (Some(tree), Some(packet_branch)) = (&packet.tree, &packet.branch) else {
            return Err(job_error(
                &place.job,
                &format!("{} has no recorded worktree or branch", packet.id),
            ));
        };
        let root = git::top(Path::new(tree)).map_err(failed)?;
        super::artefacts::require(place, &top, &root, &packet.id)?;
        let message = format!("super-code: the work of {} {}", packet.id, packet.label);
        let files = git::commit_all(&root, &message, &never).map_err(failed)?;
        for file in &files.left_out {
            left_out.push_str(&format!("left_out packet={} file={file}\n", packet.id));
        }
        taken.push(packet.id.clone());
        if git::is_merged(&merged, packet_branch) {
            super::artefacts::included(place, store, &top, &root, &packet.id)?;
            continue;
        }
        let message = format!("super-code: merge {} {}", packet.id, packet.label);
        if let Merged::Conflict(files) =
            git::merge(&merged, packet_branch, &message).map_err(failed)?
        {
            print_to_stdout(&(files.join("\n") + "\n"))?;
            return Err(job_error(
                &place.job,
                &format!(
                    "merging {} conflicts in the files above; resolve them in {}, then run \
                     `super-code packets merge {} --continue`",
                    packet.id,
                    merged.display(),
                    place.job
                ),
            ));
        }
        super::artefacts::included(place, store, &top, &root, &packet.id)?;
    }
    let merged_text = merged.display().to_string();
    store.set_job(&place.job, JobField::MergedTree, &merged_text)?;
    if !store.transition_job(&place.job, &job.status, "merged")? {
        return Err(job_error(
            &place.job,
            "the job changed during merge. Inspect its status",
        ));
    }
    let taken = if taken.is_empty() {
        "-".to_owned()
    } else {
        taken.join(",")
    };
    let left_out_path = place.dir.join(LEFT_OUT_FILE);
    fs::write(&left_out_path, &left_out).map_err(|source| Error::Io {
        path: left_out_path,
        source,
    })?;
    print_to_stdout(&format!(
        "merged job={} tree={merged_text} packets={taken}\n{left_out}",
        place.job
    ))
}

/// Where the job's result would be lost by removing its branches: `None`
/// when there is no result, or it is on the person's branch or pushed.
fn only_copy(place: &JobPlace, store: &Store, top: &Path) -> Option<String> {
    let merged = format!("super-code/{}/merged", place.job);
    let exists = git::git(top, &["rev-parse", "--verify", "-q", &merged]).is_ok();
    let steps = store.clean_steps(&place.job).unwrap_or_default();
    let kept = |step: &str, status: &str| {
        steps
            .iter()
            .any(|done| done.step == step && done.status == status)
    };
    let elsewhere = kept("apply", "applied") || kept("push", "pushed");
    (exists && !elsewhere).then(|| {
        format!(
            "its result exists only on the branch {merged}: it was neither committed onto your \
             branch nor pushed, so removing would lose it; `super-code packets remove {} \
             --force` removes it anyway",
            place.job
        )
    })
}

/// # Errors
/// [`Error::Job`] while a packet works, or when the result would be lost
/// without `force`, and the errors of git, the store and stdout.
pub(super) fn remove(place: &JobPlace, store: &Store, force: bool) -> Result<(), Error> {
    let _lock = place.lock()?;
    if !force {
        refuse_pending(place)?;
    }
    // The old branch name is free after a completed merge. Even --force
    // may not delete a new branch that someone else created there.
    let status = store.job(&place.job)?.map(|job| job.status);
    if status.as_deref() == Some("removed")
        || status.as_deref() == Some("finished")
            && store.clean_steps(&place.job)?.iter().any(|step| {
                step.step == "delivery" && matches!(step.status.as_str(), "merged" | "pr_merged")
            })
    {
        return print_to_stdout(&format!(
            "removed job={} worktrees=0 branches=0\n",
            place.job
        ));
    }
    let packets = packets_of(place, store)?;
    refuse_while_working(place, store, &packets)?;
    let (_, top) = started(place, store)?;
    if let Some(lost) = only_copy(place, store, &top).filter(|_| !force) {
        return Err(job_error(&place.job, &lost));
    }
    let result = super::clean::remove_result(place, store, force)?;
    let (removed, mut deleted) = super::artefacts::remove(place, store, &top, force)?;
    deleted += usize::from(result);
    store.set_job(&place.job, JobField::Status, &"removed")?;
    print_to_stdout(&format!(
        "removed job={} worktrees={removed} branches={deleted}\n",
        place.job
    ))
}
