//! Provides the two steps around the apply at a job's end: the push of the job's branch,
//! and the removal of the job's own worktrees and branches once its result is on the
//! person's branch, to support a job that leaves nothing behind so that what is removed
//! is never the only copy of the work.

use std::fs;

use super::super::merge::{LEFT_OUT_FILE, remove_artefacts, worktree_failed};
use super::{Cleanup, Done, position};
use crate::error::Error;
use crate::packets::git;

/// Where a push that did not happen leaves the work, until the branch is removed.
const ON_BRANCH: &str = " The work is on the local branch ";

/// Pushes the job's branch to the remote, never by force. No remote and a
/// refused push are reported, not halted: the work is safe on its local branch.
pub(super) fn push(cleanup: &Cleanup<'_>) -> Result<Done, Error> {
    let job = &cleanup.place.job;
    let local = format!("super-code/{job}/merged");
    // A piece of the base keeps two clones of one remote from pushing the
    // same name for their own job N.
    let base = &cleanup.base[..cleanup.base.len().min(7)];
    let remote_branch = format!("super-code/{job}-{base}");
    let hash = git::git(&cleanup.top, &["rev-parse", &local])
        .map_err(|error| worktree_failed(cleanup.store, &error))?;
    let short = &hash[..hash.len().min(10)];
    let Some(remote) = git::push_remote(&cleanup.top) else {
        let detail =
            format!("Not pushed: the repository has no remote.{ON_BRANCH}{local}, at {short}.");
        return Ok(Done::new("not_pushed", &[], detail));
    };
    let (status, detail) = match git::push(&cleanup.top, &remote, &local, &remote_branch) {
        Ok(()) => (
            "pushed",
            format!("Pushed: the job's branch to {remote} as {remote_branch}, at {short}."),
        ),
        Err(said) => (
            "not_pushed",
            format!(
                "Not pushed to {remote}: {said}.{ON_BRANCH}{local}, at {short}; run `super-code \
                 clean {job}` to try the push again."
            ),
        ),
    };
    Ok(Done::new(status, &[], detail))
}

/// The last step: the job's worktrees and local branches are removed once
/// its result is on the person's branch, where nothing removed is the only
/// copy of the work; otherwise they stay, and the report says where.
pub(super) fn remove(cleanup: &Cleanup<'_>) -> Result<Done, Error> {
    let job = &cleanup.place.job;
    let store = cleanup.store;
    let kept = |why: &str| {
        let folder = git::trees_root(&cleanup.top).join(job);
        let detail = format!(
            "Kept: {why}, so the job's worktrees stay in {} and its branches under \
             super-code/{job}/; `super-code packets remove {job}` removes them.",
            folder.display()
        );
        Ok(Done::new("kept", &[], detail))
    };
    let steps = store.clean_steps(job)?;
    if !(steps.iter()).any(|step| step.step == "apply" && step.status == "applied") {
        return kept("the result is not on your branch");
    }
    store.close_abandoned_runs()?;
    let live = store.runs(Some("running"), 500)?;
    if let Some(run) = live.iter().find(|run| run.job.as_deref() == Some(job)) {
        return kept(&format!("run {} of the job still works", run.run));
    }
    let left_out = fs::read_to_string(cleanup.place.dir.join(LEFT_OUT_FILE)).unwrap_or_default();
    let left_out = match left_out.lines().count() {
        0 => String::new(),
        count => format!(", and with them the {count} new file(s) left out of it"),
    };
    let (trees, branches) = remove_artefacts(store, &cleanup.top, job)?;
    // A push that did not happen no longer has the job's branch to name or to try again.
    for push in steps.iter().filter(|step| step.status == "not_pushed") {
        let why = push.detail.split(ON_BRANCH).next().unwrap_or_default();
        let detail = format!("{why} The work is on your branch.");
        cleanup.record(
            "push",
            position::PUSH,
            None,
            &Done::new("not_pushed", &[], detail),
        )?;
    }
    let detail = format!(
        "Removed: {trees} worktree(s) and {branches} local branch(es) of job {job}, now that \
         its result is on your branch{left_out}."
    );
    Ok(Done::new("removed", &[], detail))
}

/// Where the apply keeps, one pair to a line, each commit of the job and the
/// commit of the person's branch it became.
const REPLAYED_FILE: &str = "replayed.txt";

/// Notes which commit of the person's branch each of the job's commits became.
/// Without the note the report names the job's own commits, which is no fault.
pub(super) fn note_replayed(cleanup: &Cleanup<'_>, picked: &[String], before: &str, tip: &str) {
    let range = format!("{before}..{tip}");
    let now = git::git(&cleanup.top, &["rev-list", "--reverse", &range]).unwrap_or_default();
    let pairs: Vec<String> = picked
        .iter()
        .zip(now.lines())
        .map(|(was, now)| format!("{was} {now}\n"))
        .collect();
    let _ = fs::write(cleanup.folder.join(REPLAYED_FILE), pairs.concat());
}

/// The job's commits as the person's branch holds them, once the job's own
/// branch is gone: none while that branch stands.
pub(in crate::commands::packets) struct Replayed(Vec<(String, String)>);

impl Replayed {
    pub(super) fn none() -> Replayed {
        Replayed(Vec::new())
    }

    pub(super) fn of(cleanup: &Cleanup<'_>) -> Replayed {
        let noted = fs::read_to_string(cleanup.folder.join(REPLAYED_FILE)).unwrap_or_default();
        let pairs = noted.lines().filter_map(|line| line.split_once(' '));
        Replayed(
            pairs
                .map(|(was, now)| (was.to_owned(), now.to_owned()))
                .collect(),
        )
    }

    /// True once the job's branch and worktrees are gone.
    pub(in crate::commands::packets) fn is_removed(&self) -> bool {
        !self.0.is_empty()
    }

    /// `text` with each commit of the job, written whole or cut short, named
    /// as the person's branch holds it: a report must not name a commit that
    /// no branch of theirs reaches.
    pub(in crate::commands::packets) fn named(&self, text: &str) -> String {
        let mut named = String::with_capacity(text.len());
        let mut word = String::new();
        // One more character than the text has, so its last word ends too.
        for letter in text.chars().chain(['\n']) {
            if letter.is_ascii_hexdigit() {
                word.push(letter);
                continue;
            }
            let job_commit =
                (self.0.iter()).find(|(was, _)| word.len() >= 7 && was.starts_with(word.as_str()));
            match job_commit {
                Some((_, now)) => named.push_str(&now[..word.len().min(now.len())]),
                None => named.push_str(&word),
            }
            word.clear();
            named.push(letter);
        }
        named.pop();
        named
    }
}
