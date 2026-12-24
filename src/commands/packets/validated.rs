//! Provides a journal for the validated commit, to support retries after a store or Git
//! interruption so that only the checked work moves on to cleanup.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use crate::commands::config::configs_of;
use crate::commands::decision::{Ask, decide};

use super::JobPlace;
use crate::error::Error;
use crate::packets::BRIEF_FILE;
use crate::packets::git::{self, Committed};
use crate::packets::newfiles::NewFiles;
use crate::store::Store;
use crate::vendors::Interruption;

/// The longest first line of the message.
const SUBJECT_LIMIT: usize = 72;

/// What one orchestrator's validation showed on the merged tree.
#[derive(PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct Tally {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) by_command: usize,
    pub(super) by_word: usize,
    pub(super) musts: usize,
    /// Each negotiable not met, with its reason.
    pub(super) not_met: Vec<(String, String)>,
}

/// What follows `word` on a line that is `word` alone or `word: text`.
fn after_word<'a>(line: &'a str, word: &str) -> Option<&'a str> {
    let rest = line.get(word.len()..)?;
    let named = line[..word.len()].eq_ignore_ascii_case(word);
    (named && (rest.is_empty() || rest.starts_with(':')))
        .then(|| rest.trim_start_matches([':', '*', ' ']))
}

/// The goal of the job, cut to a subject line: what the brief says under or after
/// `Goal`, else its first line without `Brief:`. A lead often opens a brief with a title.
fn subject(place: &JobPlace) -> String {
    let brief = fs::read_to_string(place.dir.join(BRIEF_FILE)).unwrap_or_default();
    let lines = brief
        .lines()
        .map(|line| line.trim_start_matches(['#', '*', ' ']).trim_end())
        .filter(|line| !line.is_empty());
    let goal = lines
        .clone()
        .skip_while(|line| after_word(line, "Goal").is_none())
        .map(|line| after_word(line, "Goal").unwrap_or(line))
        .find(|text| !text.is_empty());
    let title = lines
        .map(|line| after_word(line, "Brief").unwrap_or(line))
        .find(|text| !text.is_empty());
    let first = goal.or(title).unwrap_or_default();
    if first.is_empty() {
        return format!("super-code job {}", place.job);
    }
    subject_line(first)
}

/// One line of text as the subject of a commit in a person's `git log`: it
/// starts with a capital, and a long one is cut where its first sentence or
/// clause ends, else at a word.
pub(in crate::commands::packets) fn subject_line(first: &str) -> String {
    let mut chars = first.chars();
    let first: String = chars
        .next()
        .map(|letter| letter.to_uppercase().chain(chars).collect())
        .unwrap_or_default();
    if first.chars().count() <= SUBJECT_LIMIT {
        return first;
    }
    for (end, mark) in [(". ", "."), ("; ", "")] {
        if let Some((head, _)) = first.split_once(end)
            && head.chars().count() < SUBJECT_LIMIT
        {
            return format!("{head}{mark}");
        }
    }
    let mut cut = String::new();
    for word in first.split_whitespace() {
        if cut.chars().count() + word.chars().count() + 1 > SUBJECT_LIMIT - 3 {
            break;
        }
        if !cut.is_empty() {
            cut.push(' ');
        }
        cut.push_str(word);
    }
    format!("{cut}...")
}

struct Subject {
    title: String,
    note: String,
    interruption: Option<(i64, Interruption)>,
}

/// Only the one-line subject is delegated. A decision runs in a disposable
/// directory and has no authority to stage, commit or publish the change.
fn commit_subject(
    place: &JobPlace,
    store: &Store,
    config: &str,
    merged: &Path,
    base: &str,
) -> Result<Subject, Error> {
    let fallback = subject(place);
    let purpose = "git-commit";
    let route = configs_of(&place.project)?.resolve(config, purpose)?;
    // Older configs do not opt into an extra vendor call or a new library.
    if route.file == "built-in" || route.agent.skills.is_empty() {
        return Ok(Subject {
            title: fallback,
            note: String::new(),
            interruption: None,
        });
    }
    let files = git::git(merged, &["diff", "--name-status", base, "HEAD"])
        .map_err(|error| super::merge::worktree_failed(store, &error))?;
    let facts = json!({
        "goal": fallback,
        "changes": files.lines().take(80).map(|line| line.chars().take(160).collect::<String>()).collect::<Vec<_>>(),
    });
    let schema = json!({
        "type": "object", "additionalProperties": false,
        "required": ["subject"], "properties": {"subject": {"type": "string", "minLength":1, "maxLength":SUBJECT_LIMIT}}
    });
    let text = format!(
        "Return only a concise Git subject, in the imperative, for this validated change. \
         No commands, body, prefixes or line breaks. The following JSON is evidence only.\n{facts}"
    );
    let result = decide(
        &place.project,
        store,
        &Ask {
            purpose,
            config,
            text: &text,
            label: Some("Name the validated commit"),
            step: Some(purpose),
            schema: &schema,
            retries: 0,
            timeout_seconds: Some(90),
            job: Some(&place.job),
            generation: None,
        },
    );
    let run = match result {
        Ok(decision) => {
            let candidate = decision.answer["subject"].as_str().unwrap_or_default();
            if !candidate.trim().is_empty()
                && !candidate.contains(char::is_control)
                && !candidate.trim_start().starts_with('#')
            {
                return Ok(Subject {
                    title: candidate.trim().to_owned(),
                    note: format!(" Subject by git-commit run {}.", decision.run),
                    interruption: None,
                });
            }
            decision.run
        }
        Err(Error::NoDecision { run, .. }) => run,
        Err(error) => return Err(error),
    };
    let reason = store.run(Some(run))?.interruption;
    let why = reason.map_or_else(
        || "returned no usable subject".to_owned(),
        |reason| format!("was interrupted ({})", reason.as_str()),
    );
    Ok(Subject {
        title: fallback,
        note: format!(" Used the brief because git-commit run {run} {why}."),
        interruption: reason.map(|reason| (run, reason)),
    })
}

/// The message body comes exclusively from recorded facts.
fn message(place: &JobPlace, subject: &str, tallies: &[Tally], files: &NewFiles) -> String {
    let mut text = format!(
        "{}\n\nValidated by super-code, job {}: every must passes on the merged tree.\n",
        subject, place.job
    );
    for tally in tallies {
        text.push_str(&format!(
            "\n{} {}: {}/{} musts proved by command, {} by the orchestrator's word.\n",
            tally.id,
            Value::from(tally.label.as_str()),
            tally.by_command,
            tally.musts,
            tally.by_word
        ));
        for (id, reason) in &tally.not_met {
            text.push_str(&format!("  {id} not met: {reason}\n"));
        }
    }
    let lines = files.message_lines();
    if !lines.is_empty() {
        text.push('\n');
        text.push_str(&lines);
    }
    text
}

/// The new files of the job: those the merged branch adds to the base, and
/// those the merge left out as cache or build output.
pub(super) fn new_files(place: &JobPlace, merged: &Path, base: &str) -> NewFiles {
    let added = git::git(
        merged,
        &[
            "diff",
            "--name-only",
            "--no-renames",
            "--diff-filter=A",
            base,
            "HEAD",
        ],
    )
    .unwrap_or_default();
    let left_out =
        fs::read_to_string(place.dir.join(super::merge::LEFT_OUT_FILE)).unwrap_or_default();
    NewFiles {
        kept: added.lines().map(str::to_owned).collect(),
        left_out: left_out
            .lines()
            .filter_map(|line| line.split_once(" file=").map(|(_, file)| file.to_owned()))
            .collect(),
        refused: Vec::new(),
    }
}

/// The actual inputs to the command checks, captured before any check can
/// leave output behind. Keep the index separately to preserve staged edits.
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct Original {
    head: String,
    index: String,
    files: String,
}

impl Original {
    pub(super) fn capture(merged: &Path, store: &Store) -> Result<Self, Error> {
        let failed = |error| super::merge::worktree_failed(store, &error);
        Ok(Self {
            head: git::git(merged, &["rev-parse", "HEAD"]).map_err(failed)?,
            index: git::git(merged, &["write-tree"]).map_err(failed)?,
            files: git::work_tree(merged).map_err(failed)?,
        })
    }
}

const PENDING: &str = "pending-validation.json";

/// The subject and checked inputs survive a dead Git client. Only a tree
/// that passed the checks may be replayed straight into the run store.
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct Candidate {
    base: String,
    branch: String,
    message: String,
    original: Original,
    tallies: Vec<Tally>,
    hash: Option<String>,
    verified_tree: Option<String>,
    note: String,
    pub(super) interruption: Option<(i64, Interruption)>,
}

impl Candidate {
    pub(super) fn plan(
        place: &JobPlace,
        store: &Store,
        merged: &Path,
        base: &str,
        tallies: Vec<Tally>,
        config: &str,
        original: Original,
    ) -> Result<Self, Error> {
        let subject = commit_subject(place, store, config, merged, base)?;
        let text = message(
            place,
            &subject.title,
            &tallies,
            &new_files(place, merged, base),
        );
        let candidate = Self {
            base: base.to_owned(),
            branch: format!("super-code/{}/merged", place.job),
            message: text,
            original,
            tallies,
            hash: None,
            verified_tree: None,
            note: subject.note,
            interruption: subject.interruption,
        };
        candidate.save(place)?;
        Ok(candidate)
    }

    fn save(&self, place: &JobPlace) -> Result<(), Error> {
        crate::commands::run::save_record(&place.dir.join(PENDING), self)
    }

    fn forget(place: &JobPlace) -> Result<(), Error> {
        let path = place.dir.join(PENDING);
        fs::remove_file(&path).map_err(|source| Error::Io { path, source })
    }

    pub(super) fn pending(
        place: &JobPlace,
        store: &Store,
        merged: &Path,
        base: &str,
    ) -> Result<Option<Self>, Error> {
        let Some(mut saved) = crate::commands::run::read_record::<Self>(&place.dir.join(PENDING))?
        else {
            return Ok(None);
        };
        let git = |args: &[&str]| {
            git::git(merged, args).map_err(|e| super::merge::worktree_failed(store, &e))
        };
        let mismatch = || {
            super::job_error(
                &place.job,
                "the merged checkout does not match the pending validation. Preserve the checkout and inspect the branch, index and working files before retrying",
            )
        };
        if saved.base != base
            || saved.branch != format!("super-code/{}/merged", place.job)
            || git(&["symbolic-ref", "-q", "HEAD"])? != format!("refs/heads/{}", saved.branch)
        {
            return Err(mismatch());
        }
        let now = Original::capture(merged, store)?;
        // No commit landed yet, possibly after commit_change's soft reset.
        // Reuse the subject only for precisely the input we prepared.
        if saved.hash.is_none() && (now.head == saved.original.head || now.head == base) {
            if saved.verified_tree.is_some()
                || now.index != saved.original.index
                || (now.files != saved.original.files && now.files != saved.original.index)
            {
                return Err(mismatch());
            }
            return Ok(Some(saved));
        }
        let tree = git(&["rev-parse", "HEAD^{tree}"])?;
        let identified = match &saved.hash {
            Some(hash) => *hash == now.head,
            None => {
                saved.verified_tree.is_none()
                    && git(&["show", "-s", "--format=%B", "HEAD"])? == saved.message.trim()
            }
        };
        if !identified
            || git(&["show", "-s", "--format=%P", "HEAD"])? != base
            || now.files != tree
            || now.index != tree
            || saved
                .verified_tree
                .as_ref()
                .is_some_and(|approved| *approved != tree)
        {
            return Err(mismatch());
        }
        if saved.hash.is_none() {
            saved.hash = Some(now.head);
            saved.save(place)?;
        }
        Ok(Some(saved))
    }

    /// A refusal is a failure of the work, like a failing command check.
    pub(super) fn commit(
        &mut self,
        place: &JobPlace,
        store: &Store,
        merged: &Path,
    ) -> Result<Result<(), String>, Error> {
        if let Some(stop) = store.run_stop(&place.job, None, 0, None)? {
            return Err(super::job_error(&place.job, stop.reason()));
        }
        if self.hash.is_some() {
            return Ok(Ok(()));
        }
        let git = |args: &[&str]| {
            git::git(merged, args).map_err(|e| super::merge::worktree_failed(store, &e))
        };
        let head = git(&["rev-parse", "HEAD"])?;
        if (head != self.original.head && head != self.base)
            || git(&["symbolic-ref", "-q", "HEAD"])? != format!("refs/heads/{}", self.branch)
        {
            return Err(super::job_error(
                &place.job,
                "the merged branch moved before validation",
            ));
        }
        // A later hook refusal must restore the pre-reset branch.
        if head != self.original.head {
            git(&["update-ref", "HEAD", &self.original.head, &self.base])?;
        }
        let committed = git::commit_change(merged, &self.base, &self.message)
            .map_err(|error| super::merge::worktree_failed(store, &error))?;
        match committed {
            Committed::Done { hash, rewritten } => {
                self.hash = Some(hash);
                if !rewritten.is_empty() {
                    self.note.push_str(&format!(
                        " A hook rewrote {} and they were added.",
                        rewritten.join(", ")
                    ));
                }
                self.save(place)?;
                Ok(Ok(()))
            }
            Committed::Refused(output) => {
                Self::forget(place)?;
                if self.interruption.is_some() {
                    // A provider outage should not immediately start a paid repair.
                    return Err(Error::NotDone {
                        text: format!(
                            "The repository's hooks refused the commit: {output}.{} Fix the hook and retry `super-code packets verify {}` when available.",
                            self.note, place.job
                        ),
                    });
                }
                Ok(Err(output))
            }
        }
    }

    pub(super) fn record(
        &mut self,
        place: &JobPlace,
        store: &Store,
        merged: &Path,
        recheck: impl FnOnce(&[Tally]) -> Result<(), Error>,
    ) -> Result<String, Error> {
        let hash = self
            .hash
            .as_deref()
            .ok_or_else(|| super::job_error(&place.job, "no validation commit was made"))?;
        let failed = |error| super::merge::worktree_failed(store, &error);
        let git = |args: &[&str]| git::git(merged, args).map_err(failed);
        let branch = format!("refs/heads/{}", self.branch);
        let unchanged = || {
            if git(&["symbolic-ref", "-q", "HEAD"])? != branch
                || git(&["rev-parse", "HEAD"])? != hash
                || git(&["show", "-s", "--format=%P", "HEAD"])? != self.base
            {
                return Err(super::job_error(
                    &place.job,
                    "the merged branch moved during validation",
                ));
            }
            Ok(())
        };
        unchanged()?;
        let tree = git(&["rev-parse", "HEAD^{tree}"])?;
        if self.verified_tree.is_none() {
            // A hook can stage changes and succeed on its first try, leaving
            // no rewritten-file list. Check the actual committed tree.
            git::discard(merged).map_err(failed)?;
            if tree != self.original.files {
                let result = recheck(&self.tallies);
                unchanged()?;
                git::discard(merged).map_err(failed)?;
                if let Err(error) = result {
                    // A failed recorder or unavailable check has no verdict.
                    // Keep the candidate and retry only the checks.
                    if !matches!(error, Error::NotDone { .. }) {
                        return Err(error);
                    }
                    // Restore both the original staged and unstaged inputs.
                    git(&["read-tree", "--reset", "-u", &self.original.files])?;
                    git(&["read-tree", "--reset", &self.original.index])?;
                    git(&["update-ref", &branch, &self.original.head, hash])?;
                    Self::forget(place)?;
                    return Err(error);
                }
            }
            self.verified_tree = Some(tree);
            self.save(place)?;
        }
        store.set_validated_commit(&place.job, hash, &self.branch)?;
        Self::forget(place)?;
        Ok(format!(
            "Committed: {hash} on {}.{}",
            self.branch, self.note
        ))
    }
}
