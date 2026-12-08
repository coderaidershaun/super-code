//! Provides `super-code packets merge`, `apply` and `remove`: the merge of every
//! finished orchestrator's branch, the change of the person's working tree only at
//! their word, and the removal of the job's worktrees, to support a request that ends
//! in one tested result so that nothing reaches the person's files unseen.

use std::fs;
use std::path::{Path, PathBuf};

use super::super::stdout::print_to_stdout;
use super::{JobPlace, job_error, packets_of};
use crate::error::Error;
use crate::halt;
use crate::packets::git::{self, GitError, Merged};
use crate::packets::scratch_path;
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
    let mut working = Vec::new();
    for packet in packets {
        if super::wait::is_working(store, packet)? {
            working.push(packet.id.as_str());
        }
    }
    if working.is_empty() {
        return Ok(());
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

/// # Errors
/// [`Error::Job`] while a packet works or a conflict is open, the halt
/// `worktree-failed`, and the errors of the store and of stdout.
pub(super) fn merge(place: &JobPlace, store: &Store, resume: bool) -> Result<(), Error> {
    let packets = packets_of(place, store)?;
    refuse_while_working(place, store, &packets)?;
    if store.validated_commit(&place.job)?.is_some() {
        // The job's branch now holds the validated commit and the clean-up:
        // the orchestrators' branches merged on top would be work nobody
        // verified, and the job could then be neither verified nor applied.
        return Err(job_error(
            &place.job,
            &format!(
                "it is verified and committed already; run `super-code clean {}` to resume its \
                 clean-up, or `super-code packets apply {}`",
                place.job, place.job
            ),
        ));
    }
    let (job, top) = started(place, store)?;
    let failed = |error: GitError| worktree_failed(store, &error);
    let merged = git::trees_root(&top).join(&place.job).join("merged");
    let branch = format!("super-code/{}/merged", place.job);
    let base = job.base.clone().unwrap_or_default();
    if !merged.exists() {
        git::add_worktree(&top, &merged, &branch, &base).map_err(failed)?;
    }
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
            continue;
        };
        let message = format!("super-code: the work of {} {}", packet.id, packet.label);
        let files = git::commit_all(Path::new(tree), &message, &never).map_err(failed)?;
        for file in &files.left_out {
            left_out.push_str(&format!("left_out packet={} file={file}\n", packet.id));
        }
        taken.push(packet.id.clone());
        if git::is_merged(&merged, packet_branch) {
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
    }
    let merged_text = merged.display().to_string();
    store.set_job(&place.job, JobField::MergedTree, &merged_text)?;
    store.set_job(&place.job, JobField::Status, &"merged")?;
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

/// # Errors
/// [`Error::Job`] before `verify` or when the change does not apply cleanly,
/// and the errors of git, the store and stdout.
pub(super) fn apply(place: &JobPlace, store: &Store) -> Result<(), Error> {
    let (job, top) = started(place, store)?;
    if job.status != "verified" && job.status != "finished" {
        return Err(job_error(
            &place.job,
            &format!(
                "it is {}; run `super-code packets verify {}` first",
                job.status, place.job
            ),
        ));
    }
    let applied = store.clean_steps(&place.job)?;
    if let Some(step) = applied
        .iter()
        .find(|step| step.step == "apply" && step.status == "applied")
    {
        return Err(job_error(
            &place.job,
            &format!(
                "its result is committed on your branch already: {}",
                step.detail
            ),
        ));
    }
    let failed = |error: GitError| worktree_failed(store, &error);
    let base = job.base.unwrap_or_default();
    let branch = format!("super-code/{}/merged", place.job);
    let diff = git::git_raw(&top, &["diff", "--binary", &base, &branch]).map_err(failed)?;
    let patch = scratch_path("patch");
    fs::write(&patch, &diff).map_err(|source| Error::Io {
        path: patch.clone(),
        source,
    })?;
    let patch_text = patch.display().to_string();
    let checked = git::git(&top, &["apply", "--check", &patch_text]);
    let applied = checked.and_then(|_| git::git(&top, &["apply", &patch_text]));
    // A file left in the system's temporary folder harms nothing.
    let _ = fs::remove_file(&patch);
    if let Err(error) = applied {
        return Err(job_error(
            &place.job,
            &format!(
                "the change does not apply cleanly to your working tree ({}); merge the branch \
                 {branch} by hand",
                error.reason
            ),
        ));
    }
    let files = git::git(&top, &["diff", "--name-only", &base, &branch]).map_err(failed)?;
    store.set_job(&place.job, JobField::Status, &"applied")?;
    print_to_stdout(&format!(
        "applied job={} files={}\n",
        place.job,
        files.lines().count()
    ))
}

/// Where the job's result would be lost by removing its branches: `None`
/// when there is no result, or it is on the person's branch, in their tree
/// or pushed.
fn only_copy(place: &JobPlace, store: &Store, job: &JobRecord, top: &Path) -> Option<String> {
    let merged = format!("super-code/{}/merged", place.job);
    let exists = git::git(top, &["rev-parse", "--verify", "-q", &merged]).is_ok();
    let steps = store.clean_steps(&place.job).unwrap_or_default();
    let kept = |step: &str, status: &str| {
        steps
            .iter()
            .any(|done| done.step == step && done.status == status)
    };
    let elsewhere = kept("apply", "applied") || kept("push", "pushed") || job.status == "applied";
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
    let packets = packets_of(place, store)?;
    refuse_while_working(place, store, &packets)?;
    let (job, top) = started(place, store)?;
    if let Some(lost) = only_copy(place, store, &job, &top).filter(|_| !force) {
        return Err(job_error(&place.job, &lost));
    }
    let failed = |error: GitError| worktree_failed(store, &error);
    let folder = git::trees_root(&top).join(&place.job);
    // Only what git knows as a worktree is removed: any other file in the
    // folder is not super-code's, and is no fault of the workflow.
    git::git(&top, &["worktree", "prune"]).map_err(failed)?;
    let listed = git::git(&top, &["worktree", "list", "--porcelain"]).map_err(failed)?;
    let mut removed = 0;
    for path in listed
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .filter(|path| Path::new(path).starts_with(&folder))
    {
        git::git(&top, &["worktree", "remove", "--force", path]).map_err(failed)?;
        removed += 1;
    }
    let prefix = format!("refs/heads/super-code/{}/", place.job);
    let branches = git::git(
        &top,
        &["for-each-ref", "--format=%(refname:short)", &prefix],
    )
    .map_err(failed)?;
    let mut deleted = 0;
    for branch in branches.lines().filter(|line| !line.is_empty()) {
        git::git(&top, &["branch", "-q", "-D", branch]).map_err(failed)?;
        deleted += 1;
    }
    let base_ref = format!("refs/super-code/{}/base", place.job);
    git::git(&top, &["update-ref", "-d", &base_ref]).map_err(failed)?;
    git::git(&top, &["worktree", "prune"]).map_err(failed)?;
    // An empty folder left behind harms nothing; a full one is the person's.
    let _ = fs::remove_dir(&folder);
    store.set_job(&place.job, JobField::Status, &"removed")?;
    print_to_stdout(&format!(
        "removed job={} worktrees={removed} branches={deleted}\n",
        place.job
    ))
}
