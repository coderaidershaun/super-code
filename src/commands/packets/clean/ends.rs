//! Provides the removal of temporary branches after applying a job, to support clean
//! handoff so that the report names only commits that a branch still reaches.

use std::fs;

use super::super::merge::LEFT_OUT_FILE;
use super::{Cleanup, Done};
use crate::error::Error;
use crate::packets::git;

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
    let (trees, branches) =
        super::super::artefacts::remove(cleanup.place, store, &cleanup.top, false)?;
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
