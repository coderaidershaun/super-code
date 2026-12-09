//! Provides the last step of a job: its commits brought onto the branch the person had
//! checked out when it started, to support a pipeline that always ends committed so that
//! the person never has to apply a result, and never loses a line of their own work.

use std::fs;
use std::path::{Path, PathBuf};

use super::super::merge::project_in;
use super::super::start::START_BRANCH_FILE;
use super::runs::run_agent_in;
use super::{Cleanup, Done};
use crate::error::Error;
use crate::packets::git::{self, GitError};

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
fn checked_out_in(top: &Path, branch: &str) -> Result<Option<PathBuf>, GitError> {
    let listed = git::git(top, &["worktree", "list", "--porcelain"])?;
    let mut path = None;
    for line in listed.lines() {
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
    // A scratch worktree left behind harms nothing; the next apply removes it.
    let _ = git::git(
        top,
        &[
            "worktree",
            "remove",
            "--force",
            &scratch.display().to_string(),
        ],
    );
    let _ = git::git(top, &["worktree", "prune"]);
}

/// The step: replays the job's commits on the start branch in a scratch
/// worktree, then moves that branch to them, never past the person's work.
///
/// # Errors
/// The halts of a run that cannot start and of a check that cannot run.
pub(super) fn apply(cleanup: &Cleanup<'_>) -> Result<Done, Error> {
    let job = &cleanup.place.job;
    let local = format!("super-code/{job}/merged");
    let Some(branch) = start_branch(cleanup) else {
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
        None => {
            let reason = format!("your branch {name} no longer exists");
            return Ok(not_applied(cleanup, &reason));
        }
    };
    let scratch = git::trees_root(&cleanup.top).join(job).join("apply");
    remove_scratch(&cleanup.top, &scratch);
    let replayed = replay(cleanup, &scratch, &before, &local);
    remove_scratch(&cleanup.top, &scratch);
    let (tip, picked, note) = match replayed? {
        Ok(done) => done,
        Err(NotApplied(reason)) => return Ok(not_applied(cleanup, &reason)),
    };
    match bring(cleanup, &branch, &before, &tip) {
        Ok(kept) => {
            super::ends::note_replayed(cleanup, &picked, &before, &tip);
            let detail = format!(
                "Applied: {} commit(s) on your branch {name}, {} to {}{note}. {first}{kept}",
                picked.len(),
                short(&before),
                short(&tip)
            );
            Ok(Done::new("applied", &[], detail))
        }
        Err(NotApplied(reason)) => Ok(not_applied(cleanup, &reason)),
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

/// The new tip, the commits of the job that were replayed, and a note.
type Replay = (String, Vec<String>, String);

/// Replays every commit of the job after its base on `before`, in a scratch
/// worktree; a conflict, or a gating check that fails once the person's
/// branch has moved, goes to one resolving agent. Returns the new tip, the
/// commits that were replayed and a note.
fn replay(
    cleanup: &Cleanup<'_>,
    scratch: &Path,
    before: &str,
    local: &str,
) -> Result<Result<Replay, NotApplied>, Error> {
    let top = &cleanup.top;
    let range = format!("{}..{local}", cleanup.base);
    let listed = match git::git(top, &["rev-list", "--reverse", &range]) {
        Ok(listed) => listed,
        Err(error) => return Ok(Err(error.into())),
    };
    let commits: Vec<&str> = listed.lines().filter(|line| !line.is_empty()).collect();
    let scratch_text = scratch.display().to_string();
    if let Err(error) = git::git(
        top,
        &["worktree", "add", "-q", "--detach", &scratch_text, before],
    ) {
        return Ok(Err(error.into()));
    }
    // The job was validated on its base; the branch has moved when it no
    // longer starts where the base does. A branch that had no commit starts
    // at the base itself.
    let started_at = git::git(
        top,
        &["rev-parse", "-q", "--verify", &format!("{}^", cleanup.base)],
    );
    let moved = before != cleanup.base && started_at.map_or(true, |start| start != before);
    let mut notes = Vec::new();
    let mut resolved = false;
    for commit in &commits {
        let picked = git::git(
            scratch,
            &[
                "cherry-pick",
                "--allow-empty",
                "--keep-redundant-commits",
                commit,
            ],
        );
        if picked.is_ok() {
            continue;
        }
        let files =
            git::git(scratch, &["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default();
        let files: Vec<String> = files.lines().map(str::to_owned).collect();
        let problem = format!(
            "bringing the job's commit {} onto your branch stopped on conflicts in {}",
            short(commit),
            files.join(", ")
        );
        if let Err(why) = resolve(cleanup, scratch, &problem, &files)? {
            let _ = git::git(scratch, &["cherry-pick", "--abort"]);
            return Ok(Err(why));
        }
        if let Err(error) = git::git(
            scratch,
            &["-c", "core.editor=true", "cherry-pick", "--continue"],
        ) {
            return Ok(Err(error.into()));
        }
        resolved = true;
        notes.push(format!(
            "an agent resolved conflicts in {}",
            files.join(", ")
        ));
    }
    if moved && !resolved {
        let project = project_in(scratch, cleanup.place, top);
        let failures = cleanup.gate.failures(cleanup.store, &project)?;
        if !failures.is_empty() {
            let problem = format!(
                "the job's commits apply to your branch, which gained commits since the job \
                 started, but these checks fail there:\n{}",
                failures.join("\n")
            );
            if let Err(why) = resolve(cleanup, scratch, &problem, &[])? {
                return Ok(Err(why));
            }
            let message = format!(
                "super-code job {}: fit the result to your branch",
                cleanup.place.job
            );
            if let Err(error) = git::git(scratch, &["commit", "-q", "-m", &message]) {
                return Ok(Err(error.into()));
            }
            notes.push("an agent fitted the result to your branch's new commits".to_owned());
        }
    }
    let tip = match git::git(scratch, &["rev-parse", "HEAD"]) {
        Ok(tip) => tip,
        Err(error) => return Ok(Err(error.into())),
    };
    let note = match notes.is_empty() {
        true => String::new(),
        false => format!(" ({})", notes.join("; ")),
    };
    let commits = commits.into_iter().map(str::to_owned).collect();
    Ok(Ok((tip, commits, note)))
}

/// One agent run resolves `problem` in the scratch worktree; its work is
/// kept, staged, only when no conflict marker is left and every gating
/// check passes.
fn resolve(
    cleanup: &Cleanup<'_>,
    scratch: &Path,
    problem: &str,
    conflicted: &[String],
) -> Result<Result<(), NotApplied>, Error> {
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
    if !ran.completed {
        return Ok(Err(NotApplied(format!(
            "{problem}, and the agent that resolves it ended {}",
            ran.status
        ))));
    }
    let markers = git::git(
        scratch,
        &["grep", "-n", "-I", "-e", "^<<<<<<< ", "-e", "^>>>>>>> "],
    );
    if markers.is_ok_and(|found| !found.is_empty()) {
        return Ok(Err(NotApplied(format!(
            "{problem}, and the agent left conflict markers"
        ))));
    }
    let project = project_in(scratch, cleanup.place, &cleanup.top);
    let failures = cleanup.gate.failures(cleanup.store, &project)?;
    if let Some(first) = failures.first() {
        let first = first.lines().next().unwrap_or_default();
        return Ok(Err(NotApplied(format!(
            "{problem}, and after the agent's resolution a check still fails: {first}"
        ))));
    }
    // Only what git tracks: files a run leaves, such as the configs that
    // `super-code run` writes, are not the person's.
    let mut add = vec!["add", "--"];
    add.extend(conflicted.iter().map(String::as_str));
    let staged = match conflicted.is_empty() {
        true => Ok(String::new()),
        false => git::git(scratch, &add),
    };
    if let Err(error) = staged.and_then(|_| git::git(scratch, &["add", "-u"])) {
        return Ok(Err(error.into()));
    }
    Ok(Ok(()))
}

/// Whether the newest stash applies cleanly on `tip`, tried in a scratch worktree.
fn stash_fits(cleanup: &Cleanup<'_>, tip: &str) -> bool {
    let top = &cleanup.top;
    let trial = git::trees_root(top)
        .join(&cleanup.place.job)
        .join("apply-trial");
    remove_scratch(top, &trial);
    let trial_text = trial.display().to_string();
    let fits = git::git(
        top,
        &["worktree", "add", "-q", "--detach", &trial_text, tip],
    )
    .and_then(|_| git::git(&trial, &["stash", "apply", "-q"]))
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
    let message = format!(
        "super-code job {}: your uncommitted work",
        cleanup.place.job
    );
    git::git(
        &tree,
        &["stash", "push", "-q", "--include-untracked", "-m", &message],
    )?;
    // Try the person's work on the result in a scratch worktree first, so
    // their own tree never holds a half-applied stash.
    if !stash_fits(cleanup, tip) {
        // The tree is as the stash left it, so its work comes back whole.
        let kept = match git::git(&tree, &["stash", "pop", "-q"]) {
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
        let _ = git::git(&tree, &["stash", "pop", "-q"]);
        return Err(NotApplied(format!(
            "git would not fast-forward your branch: {}",
            error.reason
        )));
    }
    match git::git(&tree, &["stash", "pop", "-q"]) {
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
