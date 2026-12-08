//! Provides the commit that marks a job's validation as met, made by super-code
//! itself when every must passes on the merged tree, to support a checkpoint between
//! validated work and the steps that follow so that it never rests on an agent's choice.

use std::fs;
use std::path::Path;

use serde_json::Value;

use super::JobPlace;
use crate::error::Error;
use crate::packets::BRIEF_FILE;
use crate::packets::git::{self, Committed};
use crate::packets::newfiles::NewFiles;
use crate::store::Store;

/// The longest first line of the message.
const SUBJECT_LIMIT: usize = 72;

/// What one orchestrator's validation showed on the merged tree.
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

/// The message, from recorded facts only.
pub(super) fn message(place: &JobPlace, tallies: &[Tally], files: &NewFiles) -> String {
    let mut text = format!(
        "{}\n\nValidated by super-code, job {}: every must passes on the merged tree.\n",
        subject(place),
        place.job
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

/// Makes the commit on the job's merged branch and records it. A refusal by
/// the repository's hooks is a failure of the work, like a must that fails on
/// the merged tree: the lead is told, and `verify` is run again after the fix.
///
/// # Errors
/// [`Error::NotDone`] with the hooks' output, the halt `worktree-failed`, and
/// the errors of the store.
pub(super) fn commit(
    place: &JobPlace,
    store: &Store,
    merged: &Path,
    base: &str,
    tallies: &[Tally],
) -> Result<String, Error> {
    let branch = format!("super-code/{}/merged", place.job);
    let text = message(place, tallies, &new_files(place, merged, base));
    let committed = git::commit_change(merged, base, &text)
        .map_err(|error| super::merge::worktree_failed(store, &error))?;
    match committed {
        Committed::Done { hash, rewritten } => {
            store.set_validated_commit(&place.job, &hash, &branch)?;
            let mut line = format!("Committed: {hash} on {branch}.");
            if !rewritten.is_empty() {
                line.push_str(&format!(
                    " A hook rewrote {} and they were added.",
                    rewritten.join(", ")
                ));
            }
            Ok(line)
        }
        Committed::Refused(output) => Err(Error::NotDone {
            text: format!(
                "job {}: the repository's hooks refused the commit of the validated work. Fix \
                 what they report through the orchestrators' loop, then run `super-code \
                 packets verify {}` again. The hooks said: {}",
                place.job,
                place.job,
                output.replace('\n', " | ")
            ),
        }),
    }
}
