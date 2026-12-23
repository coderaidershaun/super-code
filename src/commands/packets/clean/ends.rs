//! Provides durable delivery records, to support recovery so that a
//! checked result stays reachable until its destination is confirmed.

use std::fs;
use std::path::{Path, PathBuf};

use super::super::merge::LEFT_OUT_FILE;
use super::super::{JobPlace, job_error};
use super::{Cleanup, Done};
use crate::commands::run::{Checkpoint, read_record, save_record};
use crate::error::Error;
use crate::packets::git;
use crate::store::Store;

/// The checked tree may exist only in a detached worktree when the parent
/// exits. Keep it reachable until the store acknowledges the delivery.
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct Replay {
    branch: String,
    source: String,
    pub(super) before: String,
    pub(super) root: PathBuf,
    pub(super) notes: Vec<String>,
    phase: Phase,
}

#[derive(serde::Serialize, serde::Deserialize)]
enum Phase {
    Picking,
    Resolving {
        parent: String,
        tree: Option<String>,
        note: String,
    },
    Ready {
        tip: String,
    },
}

pub(in crate::commands::packets) const REPLAY: &str = "replay.json";
/// Local job state must remain visible even in a project without Git ignores.
pub(super) const EXCLUDE_STATE: &str = ":(exclude,glob)**/.super-code/**";

impl Replay {
    fn changed(&self, cleanup: &Cleanup<'_>) -> Error {
        job_error(
            &cleanup.place.job,
            &format!(
                "the interrupted replay at {} no longer matches the job or its start branch. The checkout is kept for inspection",
                self.root.display()
            ),
        )
    }

    fn save(&self, cleanup: &Cleanup<'_>) -> Result<(), Error> {
        save_record(&cleanup.folder.join(REPLAY), self)
    }

    fn check_root(&self, cleanup: &Cleanup<'_>) -> Result<(), Error> {
        let root = &self.root;
        let safe = root
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("super-code-apply-"))
            && root.parent() == fs::canonicalize(std::env::temp_dir()).ok().as_deref()
            && git::top(root).is_ok_and(|top| &top == root)
            && git::main_top(root).is_ok_and(|top| top == cleanup.top)
            && git::git(root, &["symbolic-ref", "-q", "HEAD"]).is_err()
            && git::is_merged(root, &self.before);
        if !safe {
            return Err(self.changed(cleanup));
        }
        Ok(())
    }

    pub(super) fn open(
        cleanup: &Cleanup<'_>,
        branch: &str,
        current: &str,
        source: &str,
    ) -> Result<Self, Error> {
        let job = &cleanup.place.job;
        let failed = |error: git::GitError| job_error(job, &error.to_string());
        let source = git::git(&cleanup.top, &["rev-parse", "--verify", source]).map_err(failed)?;
        if let Some(mut saved) = read_record::<Self>(&cleanup.folder.join(REPLAY))? {
            saved.check_root(cleanup)?;
            let head = git::git(&saved.root, &["rev-parse", "HEAD"]).map_err(failed)?;
            if saved.branch != branch
                || saved.source != source
                || (current != saved.before && !saved.delivered(cleanup, current))
            {
                return Err(saved.changed(cleanup));
            }
            match &saved.phase {
                Phase::Ready { tip } if *tip != head => return Err(saved.changed(cleanup)),
                Phase::Resolving { parent, .. } if *parent != head => saved.committed(cleanup)?,
                _ => {}
            }
            saved.restore(cleanup, current)?;
            return Ok(saved);
        }
        if Checkpoint::read(&cleanup.folder)?.is_some() {
            return Err(job_error(
                job,
                "the interrupted resolver has no replay record. Its checkout is kept",
            ));
        }
        let root = crate::packets::scratch_path("apply");
        git::git(
            &cleanup.top,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                &root.display().to_string(),
                current,
            ],
        )
        .map_err(failed)?;
        let replay = Self {
            branch: branch.to_owned(),
            before: current.to_owned(),
            source,
            root: git::top(&root).map_err(failed)?,
            phase: Phase::Picking,
            notes: Vec::new(),
        };
        replay.save(cleanup)?;
        Ok(replay)
    }

    /// One replay has a unique checkout name, even across projects that
    /// share a repository and have jobs with the same number.
    pub(super) fn stash_name(&self, cleanup: &Cleanup<'_>) -> String {
        format!(
            "super-code job {}: your uncommitted work ({})",
            cleanup.place.job,
            self.root.file_name().unwrap_or_default().to_string_lossy()
        )
    }

    pub(super) fn stash_id(&self, cleanup: &Cleanup<'_>) -> Result<Option<String>, git::GitError> {
        let label = format!(": {}", self.stash_name(cleanup));
        let list = git::git(&cleanup.top, &["stash", "list", "--format=%H %P %gs"])?;
        let found = list.lines().find(|line| {
            line.ends_with(&label) && line.split_whitespace().nth(1) == Some(&self.before)
        });
        Ok(found
            .and_then(|line| line.split_once(' '))
            .map(|(id, _)| id.to_owned()))
    }

    /// A stash pushed after this one belongs to someone else. Apply by
    /// object ID, then locate the restored entry again before dropping it.
    pub(super) fn put_back(tree: &Path, id: &str) -> Result<(), git::GitError> {
        git::git(tree, &["stash", "apply", "-q", "--index", id])?;
        let stashes = git::git(tree, &["stash", "list", "--format=%H"])?;
        if let Some(index) = stashes.lines().position(|oid| oid == id) {
            git::git(
                tree,
                &["stash", "drop", "-q", &format!("stash@{{{index}}}")],
            )?;
        }
        Ok(())
    }

    /// The parent may have exited between stash and fast-forward, or
    /// between fast-forward and restoration. Respect any intervening edits.
    fn restore(&self, cleanup: &Cleanup<'_>, current: &str) -> Result<(), Error> {
        let Some(tip) = self.tip() else { return Ok(()) };
        let failed = |error: git::GitError| job_error(&cleanup.place.job, &error.to_string());
        let Some(id) = self.stash_id(cleanup).map_err(failed)? else {
            return Ok(());
        };
        let blocked = || {
            job_error(
                &cleanup.place.job,
                &format!(
                    "local edits are in stash {id}. The start branch or checkout changed. Inspect git stash list before retrying clean"
                ),
            )
        };
        let tree = super::apply::checked_out_in(&cleanup.top, &self.branch)
            .map_err(failed)?
            .ok_or_else(blocked)?;
        let status =
            git::git(&tree, &["status", "--porcelain", "--", EXCLUDE_STATE]).map_err(failed)?;
        if !status.is_empty() || (current != self.before && current != tip) {
            return Err(blocked());
        }
        Self::put_back(&tree, &id).map_err(failed)
    }

    pub(super) fn delivered(&self, cleanup: &Cleanup<'_>, current: &str) -> bool {
        self.tip().is_some_and(|tip| {
            tip == current
                || git::git(&cleanup.top, &["merge-base", "--is-ancestor", tip, current]).is_ok()
        })
    }

    pub(super) fn tip(&self) -> Option<&str> {
        match &self.phase {
            Phase::Ready { tip } => Some(tip),
            _ => None,
        }
    }

    pub(super) fn resolving(&self) -> bool {
        matches!(self.phase, Phase::Resolving { .. })
    }

    /// Include any earlier resolutions in the same replay. The patch
    /// applies to the original branch tip, even after Git drops the tree.
    pub(super) fn preserve(
        &self,
        cleanup: &Cleanup<'_>,
        name: &str,
        reason: &str,
    ) -> Result<String, Error> {
        let patch = cleanup.save_patch(&self.root, &self.before, name)?;
        Ok(format!(
            "{reason}. Resolver edits are saved at {}",
            patch.display()
        ))
    }

    pub(super) fn begin(&mut self, cleanup: &Cleanup<'_>, note: String) -> Result<(), Error> {
        if !self.resolving() {
            let parent =
                git::git(&self.root, &["rev-parse", "HEAD"]).map_err(|_| self.changed(cleanup))?;
            self.phase = Phase::Resolving {
                parent,
                tree: None,
                note,
            };
            self.save(cleanup)?;
        }
        Ok(())
    }

    pub(super) fn stage(&mut self, cleanup: &Cleanup<'_>) -> Result<(), Error> {
        let staged = git::git(&self.root, &["write-tree"]).map_err(|_| self.changed(cleanup))?;
        let Phase::Resolving { tree, .. } = &mut self.phase else {
            return Err(self.changed(cleanup));
        };
        *tree = Some(staged);
        self.save(cleanup)
    }

    /// A commit can succeed just before the recorder dies. Only the exact
    /// staged tree on the recorded parent consumes the resolver's checkpoint.
    pub(super) fn committed(&mut self, cleanup: &Cleanup<'_>) -> Result<(), Error> {
        let Phase::Resolving {
            parent,
            tree: Some(tree),
            note,
        } = &self.phase
        else {
            return Err(self.changed(cleanup));
        };
        let actual = git::git(&self.root, &["log", "-1", "--format=%P %T"])
            .map_err(|_| self.changed(cleanup))?;
        if actual != format!("{parent} {tree}") {
            return Err(self.changed(cleanup));
        }
        if Checkpoint::read(&cleanup.folder)?.is_some() {
            Checkpoint::complete(&cleanup.folder)?;
        }
        self.notes.push(note.clone());
        self.phase = Phase::Picking;
        self.save(cleanup)
    }

    pub(super) fn ready(&mut self, cleanup: &Cleanup<'_>) -> Result<(), Error> {
        let tip =
            git::git(&self.root, &["rev-parse", "HEAD"]).map_err(|_| self.changed(cleanup))?;
        self.phase = Phase::Ready { tip };
        self.save(cleanup)
    }

    /// Remove only the detached checkout recorded by this job. Re-entry
    /// also covers a stop between Git removal and unlinking the record.
    pub(super) fn finish(cleanup: &Cleanup<'_>) -> Result<(), Error> {
        let path = cleanup.folder.join(REPLAY);
        let Some(saved) = read_record::<Self>(&path)? else {
            return Ok(());
        };
        if saved
            .root
            .try_exists()
            .map_err(|_| saved.changed(cleanup))?
        {
            saved.check_root(cleanup)?;
            git::git(
                &cleanup.top,
                &[
                    "worktree",
                    "remove",
                    "--force",
                    &saved.root.display().to_string(),
                ],
            )
            .map_err(|error| job_error(&cleanup.place.job, &error.to_string()))?;
        }
        if saved.resolving() && Checkpoint::read(&cleanup.folder)?.is_some() {
            Checkpoint::complete(&cleanup.folder)?;
        }
        fs::remove_file(&path).map_err(|source| Error::Io { path, source })
    }
}

/// Keep the job's branches while they hold the only copy of the work
/// or a run is still using them.
pub(super) fn kept(cleanup: &Cleanup<'_>) -> Result<Option<Done>, Error> {
    let job = &cleanup.place.job;
    let store = cleanup.store;
    let kept = |why: &str| {
        let folder = git::trees_root(&cleanup.top).join(job);
        let detail = format!(
            "Kept: {why}, so the job's worktrees stay in {} and its branches under \
             super-code/{job}/; `super-code packets remove {job}` removes them.",
            folder.display()
        );
        Ok(Some(Done::new("kept", &[], detail)))
    };
    let steps = store.clean_steps(job)?;
    if !(steps.iter()).any(|step| step.step == "apply" && step.status == "applied") {
        return kept("the result is not on your branch");
    }
    store.close_abandoned_runs()?;
    let live = store.sessions(job)?;
    if let Some(run) = live
        .iter()
        .find(|run| crate::commands::run::active_other(run))
    {
        return kept(&format!("run {} of the job still works", run.run));
    }
    Ok(None)
}

/// The worktree receipts remain available even after the merged checkout
/// is gone, so an interrupted removal can finish from the project root.
pub(super) fn remove(place: &JobPlace, store: &Store, top: &Path) -> Result<Done, Error> {
    let job = &place.job;
    let left_out = fs::read_to_string(place.dir.join(LEFT_OUT_FILE)).unwrap_or_default();
    let left_out = match left_out.lines().count() {
        0 => String::new(),
        count => format!(", and with them the {count} new file(s) left out of it"),
    };
    let (trees, branches) = super::super::artefacts::remove(place, store, top, false)?;
    let detail = match (trees, branches) {
        (0, 0) => format!(
            "Removed: the worktrees and local branches of job {job} were already gone when \
             cleanup resumed{left_out}. Its result is on your branch."
        ),
        _ => format!(
            "Removed: {trees} worktree(s) and {branches} local branch(es) of job {job}, now that \
             its result is on your branch{left_out}."
        ),
    };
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
