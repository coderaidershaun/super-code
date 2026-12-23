//! Provides delivery onto the start branch, to support local jobs
//! so that the result preserves the person's later work.

use std::fs;
use std::path::{Path, PathBuf};

use super::super::launch::START_BRANCH_FILE;
use super::super::merge::project_in;
use super::ends::{EXCLUDE_STATE, Replay};
use super::runs::run_agent_in;
use super::{Cleanup, Done};
use crate::commands::run::require_idle;
use crate::error::Error;
use crate::packets::git::{self, GitError};
use crate::packets::scratch_path;

/// The purpose of the agent that resolves a conflict between the job's
/// commits and what the person's branch gained since the job started.
const RESOLVER: &str = "tier-strong";

/// Why the result was not brought over, for the final message.
struct NotApplied(String);

impl From<GitError> for NotApplied {
    fn from(error: GitError) -> NotApplied {
        NotApplied(format!("git failed: {}", error.reason))
    }
}

fn short(hash: &str) -> &str {
    &hash[..hash.len().min(10)]
}

/// The branch the job started on: `refs/heads/<name>`, or `None` when the
/// person had none checked out. A job started before the branch was kept
/// takes the branch checked out now.
fn start_branch(cleanup: &Cleanup<'_>) -> Option<String> {
    let kept = fs::read_to_string(cleanup.place.dir.join(START_BRANCH_FILE));
    let name = match kept {
        Ok(text) => text.trim().to_owned(),
        Err(_) => git::git(&cleanup.top, &["symbolic-ref", "-q", "HEAD"]).unwrap_or_default(),
    };
    (!name.is_empty()).then_some(name)
}

/// What the message adds when the branch had no commit at the start.
const FIRST_COMMIT: &str = "It had no commit when the job started, so its first commit now holds \
                            the files you had then. ";

/// Gives a branch that still has no commit the job's base, the person's files
/// as they were at the start, so that the result has something to go on top
/// of. The working files stay as they are. `None` when the branch is not the
/// one checked out with no commit, or the job did not start on such a branch.
fn adopt_base(cleanup: &Cleanup<'_>, branch: &str) -> Option<String> {
    let top = &cleanup.top;
    let base = &cleanup.base;
    let unborn = git::git(top, &["symbolic-ref", "-q", "HEAD"]).ok()? == branch;
    let rootless = git::git(top, &["rev-parse", "-q", "--verify", &format!("{base}^")]).is_err();
    if !(unborn && rootless) {
        return None;
    }
    // An empty old value: only when the branch still does not exist.
    git::git(top, &["update-ref", branch, base, ""]).ok()?;
    git::git(top, &["reset", "-q"]).ok()?;
    Some(base.clone())
}

/// The worktree that has `branch` checked out, if any does.
pub(super) fn checked_out_in(top: &Path, branch: &str) -> Result<Option<PathBuf>, GitError> {
    let listed = git::git(top, &["worktree", "list", "--porcelain", "-z"])?;
    let mut path = None;
    for line in listed.split_terminator('\0') {
        if let Some(found) = line.strip_prefix("worktree ") {
            path = Some(PathBuf::from(found));
        } else if line.strip_prefix("branch ") == Some(branch) {
            return Ok(path);
        }
    }
    Ok(None)
}

/// Removes the scratch worktree the commits were replayed in.
fn remove_scratch(top: &Path, scratch: &Path) {
    let _ = git::git(
        top,
        &[
            "worktree",
            "remove",
            "--force",
            &scratch.display().to_string(),
        ],
    );
}

/// The step: replays the job's commits on the start branch in a scratch
/// worktree, then moves that branch to them, never past the person's work.
///
/// # Errors
/// The halts of a run that cannot start and of a check that cannot run.
pub(super) fn apply(cleanup: &Cleanup<'_>) -> Result<Done, Error> {
    let _checkout = cleanup.place.checkout_lock(cleanup.store)?;
    let job = &cleanup.place.job;
    let local = format!("super-code/{job}/merged");
    let pending = cleanup.folder.join(super::REPLAY).exists();
    let Some(branch) = start_branch(cleanup) else {
        if pending {
            return Err(super::super::job_error(
                job,
                "the paused replay needs its original branch",
            ));
        }
        return Ok(not_applied(
            cleanup,
            "you had no branch checked out when the job started",
        ));
    };
    let name = branch.trim_start_matches("refs/heads/").to_owned();
    let found = git::git(&cleanup.top, &["rev-parse", "--verify", "-q", &branch]);
    let (before, first) = match found.ok().or_else(|| adopt_base(cleanup, &branch)) {
        Some(before) if before == cleanup.base => (before, FIRST_COMMIT),
        Some(before) => (before, ""),
        None if pending => {
            return Err(super::super::job_error(
                job,
                "the paused replay needs its original branch",
            ));
        }
        None => {
            let reason = format!("your branch {name} no longer exists");
            return Ok(not_applied(cleanup, &reason));
        }
    };
    let mut progress = Replay::open(cleanup, &branch, &before, &local)?;
    let range = format!("{}..{local}", cleanup.base);
    let listed = git::git(&cleanup.top, &["rev-list", "--reverse", &range])
        .map_err(|error| super::super::job_error(job, &error.to_string()))?;
    let picked: Vec<String> = listed.lines().map(str::to_owned).collect();
    if progress.tip().is_none() {
        if let Err(NotApplied(reason)) = replay(cleanup, &mut progress, &picked)? {
            return Ok(not_applied(cleanup, &reason));
        }
        progress.ready(cleanup)?;
    }
    let tip = progress
        .tip()
        .ok_or_else(|| super::super::job_error(job, "missing replay tip"))?;
    let note = match progress.notes.is_empty() {
        true => String::new(),
        false => format!(" ({})", progress.notes.join("; ")),
    };
    let result = if progress.delivered(cleanup, &before) {
        Ok("Already applied before the interruption.".to_owned())
    } else {
        crate::commands::master::allow_job(cleanup.store, job)?;
        bring(cleanup, &progress, &branch, &before, tip)
    };
    let before = progress.before.as_str();
    match result {
        Ok(kept) => {
            super::ends::note_replayed(cleanup, &picked, before, tip);
            let detail = format!(
                "Applied: {} commit(s) on your branch {name}, {} to {}{note}. {first}{kept}",
                picked.len(),
                short(before),
                short(tip)
            );
            Ok(Done::new("applied", &[], detail))
        }
        Err(NotApplied(reason)) => {
            let reason = if progress.notes.is_empty() {
                reason
            } else {
                progress.preserve(cleanup, &format!("replay-{tip}.patch"), &reason)?
            };
            Ok(not_applied(cleanup, &reason))
        }
    }
}

fn not_applied(cleanup: &Cleanup<'_>, reason: &str) -> Done {
    let job = &cleanup.place.job;
    Done::new(
        "not_applied",
        &[],
        format!(
            "Not applied: {reason}. The result is committed on the branch super-code/{job}/merged; \
             to bring it onto your branch, run `super-code clean {job}`, which runs only this step again \
             (the clean-up itself is done)."
        ),
    )
}

/// Resume the first uncommitted change. A stopped resolver owns both the
/// checkout and its index until the checked commit has been identified.
fn replay(
    cleanup: &Cleanup<'_>,
    progress: &mut Replay,
    commits: &[String],
) -> Result<Result<(), NotApplied>, Error> {
    let top = &cleanup.top;
    let scratch = progress.root.clone();
    let scratch = scratch.as_path();
    let before = progress.before.as_str();
    let job = &cleanup.place.job;
    let failed = |error: GitError| super::super::job_error(job, &error.to_string());
    let range = format!("{before}..HEAD");
    let count: usize = git::git(scratch, &["rev-list", "--first-parent", "--count", &range])
        .map_err(failed)?
        .parse()
        .map_err(|_| super::super::job_error(job, "invalid replay count"))?;
    // The job was validated on its base; the branch has moved when it no
    // longer starts where the base does. A branch that had no commit starts
    // at the base itself.
    let started_at = git::git(
        top,
        &["rev-parse", "-q", "--verify", &format!("{}^", cleanup.base)],
    );
    let moved = before != cleanup.base && started_at.map_or(true, |start| start != before);
    let pending_commit = || {
        git::git(
            scratch,
            &["rev-parse", "--verify", "-q", "CHERRY_PICK_HEAD"],
        )
        .ok()
    };
    let picking = pending_commit();
    if count > commits.len() + usize::from(!progress.notes.is_empty())
        || ((progress.resolving() || picking.is_some()) && picking.as_ref() != commits.get(count))
    {
        return Err(super::super::job_error(
            job,
            "the paused replay no longer matches the pending commit. The checkout is kept",
        ));
    }
    for (index, commit) in commits.iter().enumerate().skip(count) {
        if !(index == count && picking.is_some()) {
            let picked = git::git(
                scratch,
                &[
                    "cherry-pick",
                    "--allow-empty",
                    "--keep-redundant-commits",
                    commit,
                ],
            );
            match picked {
                Ok(_) => continue,
                Err(error) if pending_commit().as_ref() != Some(commit) => {
                    return Err(failed(error));
                }
                Err(_) => {}
            }
        }
        let files =
            git::git(scratch, &["diff", "--name-only", "-z", "--diff-filter=U"]).map_err(failed)?;
        let files: Vec<String> = files.split_terminator('\0').map(str::to_owned).collect();
        let problem = format!(
            "bringing the job's commit {} onto your branch stopped on conflicts in {}",
            short(commit),
            files.join(", ")
        );
        progress.begin(
            cleanup,
            format!("an agent resolved conflicts in {}", files.join(", ")),
        )?;
        if let Err(why) = resolve(cleanup, progress, &problem, &files)? {
            return Ok(Err(why));
        }
        progress.stage(cleanup)?;
        git::git(
            scratch,
            &["-c", "core.editor=true", "cherry-pick", "--continue"],
        )
        .map_err(failed)?;
        progress.committed(cleanup)?;
    }
    // A resolution proves only its own commit. Later picks can break the
    // combined result. An extra commit is the checked final repair itself.
    if moved && count <= commits.len() {
        let project = project_in(scratch, cleanup.place, top);
        let failures = if progress.resolving() {
            Vec::new()
        } else {
            cleanup.gate.failures(cleanup.store, &project)?
        };
        if progress.resolving() || !failures.is_empty() {
            let problem = format!(
                "the job's commits apply to your branch, which gained commits since the job \
                 started, but these checks fail there:\n{}",
                failures.join("\n")
            );
            progress.begin(
                cleanup,
                "an agent fitted the result to your branch's new commits".to_owned(),
            )?;
            if let Err(why) = resolve(cleanup, progress, &problem, &[])? {
                return Ok(Err(why));
            }
            let message = format!("super-code job {job}: fit the result to your branch");
            progress.stage(cleanup)?;
            git::git(scratch, &["commit", "-q", "-m", &message]).map_err(failed)?;
            progress.committed(cleanup)?;
        }
    }
    Ok(Ok(()))
}

/// One agent run resolves `problem` in the scratch worktree; its work is
/// kept, staged, only when no conflict marker is left and every gating
/// check passes.
fn resolve(
    cleanup: &Cleanup<'_>,
    progress: &Replay,
    problem: &str,
    conflicted: &[String],
) -> Result<Result<(), NotApplied>, Error> {
    let scratch = &progress.root;
    let conflict = !conflicted.is_empty();
    let commands: String = cleanup
        .gate
        .commands()
        .iter()
        .map(|command| format!("  - `{command}`\n"))
        .collect();
    let task = match conflict {
        true => {
            "Resolve every conflict: keep both what the branch changed and what the job \
                 changed, and remove every conflict marker."
        }
        false => {
            "Change the files so that every check passes, keeping both what the branch \
                  changed and what the job changed."
        }
    };
    let prompt = format!(
        "## Your task: bring job {job}'s result onto the person's branch\n\n\
         super-code is putting the validated, cleaned-up commits of job {job} onto the branch \
         the person works on, in this folder. {problem}.\n\n{task}\n\n\
         Do not commit, and run no git command that changes the index, a branch or history. \
         When you end, super-code runs each of these commands, and each must pass:\n{commands}\
         End with a short report of what you changed.\n",
        job = cleanup.place.job,
    );
    let ran = run_agent_in(
        cleanup,
        scratch,
        "apply-resolve",
        (RESOLVER, Some(crate::commands::run::RESOLVE)),
        &prompt,
        cleanup.settings.minutes * 60,
    )?;
    require_idle(cleanup.store, &cleanup.place.job)?;
    let reject = |reason: String| {
        let name = format!("rejected-{}.patch", ran.run);
        progress
            .preserve(cleanup, &name, &reason)
            .map(|why| Err(NotApplied(why)))
    };
    let markers = git::git(
        scratch,
        &["grep", "-n", "-I", "-e", "^<<<<<<< ", "-e", "^>>>>>>> "],
    );
    if markers.is_ok_and(|found| !found.is_empty()) {
        return reject(format!("{problem}, and the agent left conflict markers"));
    }
    let project = project_in(scratch, cleanup.place, &cleanup.top);
    let failures = cleanup.gate.failures(cleanup.store, &project)?;
    if let Some(first) = failures.first() {
        let first = first.lines().next().unwrap_or_default();
        return reject(format!(
            "{problem}, and after the agent's resolution a check still fails: {first}"
        ));
    }
    // Only what git tracks: files a run leaves, such as the configs that
    // `super-code run` writes, are not the person's.
    let mut add = vec!["add", "--"];
    add.extend(conflicted.iter().map(String::as_str));
    let staged = match conflicted.is_empty() {
        true => Ok(String::new()),
        false => git::git(scratch, &add),
    };
    staged
        .and_then(|_| git::git(scratch, &["add", "-u"]))
        .map_err(|error| super::super::job_error(&cleanup.place.job, &error.to_string()))?;
    Ok(Ok(()))
}

/// Try the exact saved edits and index on the result in a scratch worktree.
fn stash_fits(cleanup: &Cleanup<'_>, tip: &str, id: &str) -> bool {
    let top = &cleanup.top;
    let trial = scratch_path("apply-trial");
    let trial_text = trial.display().to_string();
    let fits = git::git(
        top,
        &["worktree", "add", "-q", "--detach", &trial_text, tip],
    )
    .and_then(|_| git::git(&trial, &["stash", "apply", "-q", "--index", id]))
    .is_ok();
    remove_scratch(top, &trial);
    fits
}

/// Moves `branch` from `before` to `tip`. Where it is checked out, git's own
/// fast-forward brings the files, and refuses rather than overwrite a local
/// change; uncommitted changes to the files the job changed are set aside in
/// a stash and put back on top, or everything is put back as it was.
fn bring(
    cleanup: &Cleanup<'_>,
    progress: &Replay,
    branch: &str,
    before: &str,
    tip: &str,
) -> Result<String, NotApplied> {
    let top = &cleanup.top;
    let Some(tree) = checked_out_in(top, branch)? else {
        git::git(top, &["update-ref", branch, tip, before])?;
        return Ok("It was not checked out, so no file of yours changed.".to_owned());
    };
    let changed = git::git(&tree, &["diff", "--name-only", before, tip])?;
    // Two lists of bare paths: `status --porcelain` starts its first line with
    // a space that the trimmed output of `git` would lose.
    let edited = git::git(&tree, &["diff", "--name-only", "HEAD"])?;
    let untracked = git::git(&tree, &["ls-files", "--others", "--exclude-standard"])?;
    let dirty: Vec<&str> = edited.lines().chain(untracked.lines()).collect();
    let overlap: Vec<&str> = changed
        .lines()
        .filter(|path| dirty.contains(path))
        .collect();
    if overlap.is_empty() {
        git::git(&tree, &["merge", "-q", "--ff-only", tip]).map_err(|error| {
            NotApplied(format!(
                "git would not fast-forward your branch: {}",
                error.reason
            ))
        })?;
        let kept = match dirty.is_empty() {
            true => "Your working tree had no uncommitted change.",
            false => "Your uncommitted changes stay uncommitted.",
        };
        return Ok(kept.to_owned());
    }
    let message = progress.stash_name(cleanup);
    git::git(
        &tree,
        &[
            "stash",
            "push",
            "-q",
            "--include-untracked",
            "-m",
            &message,
            "--",
            EXCLUDE_STATE,
        ],
    )?;
    let id = progress
        .stash_id(cleanup)?
        .ok_or_else(|| NotApplied(format!("cannot locate the stash {message}")))?;
    // Try the person's work on the result in a scratch worktree first, so
    // their own tree never holds a half-applied stash.
    if !stash_fits(cleanup, tip, &id) {
        // The tree is as the stash left it, so its work comes back whole.
        let kept = match Replay::put_back(&tree, &id) {
            Ok(_) => "your branch and your changes are as they were".to_owned(),
            Err(_) => format!(
                "your branch is as it was, and your changes are kept in the stash `{message}` \
                 (`git stash list`)"
            ),
        };
        return Err(NotApplied(format!(
            "your uncommitted changes to {} conflict with the job's change, so nothing was \
             applied: {kept}. Commit or stash them first",
            overlap.join(", ")
        )));
    }
    if let Err(error) = git::git(&tree, &["merge", "-q", "--ff-only", tip]) {
        let reason = error.reason;
        let kept = match Replay::put_back(&tree, &id) {
            Ok(()) => "your changes were restored".to_owned(),
            Err(_) => format!("your changes are in stash {id}"),
        };
        return Err(NotApplied(format!(
            "git would not fast-forward your branch: {reason}. {kept}"
        )));
    }
    match Replay::put_back(&tree, &id) {
        Ok(_) => Ok(format!(
            "Your uncommitted changes, also to {}, stay uncommitted on top.",
            overlap.join(", ")
        )),
        Err(_) => Ok(format!(
            "Your uncommitted changes did not go back on top cleanly; they are kept whole in \
             the stash `{message}` (`git stash list`)."
        )),
    }
}
