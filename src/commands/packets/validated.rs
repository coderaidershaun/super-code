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

/// The goal of the job: the first line of its brief, cut to a subject line.
fn subject(place: &JobPlace) -> String {
    let brief = fs::read_to_string(place.dir.join(BRIEF_FILE)).unwrap_or_default();
    let first = brief
        .lines()
        .map(|line| line.trim_start_matches('#').trim())
        .find(|line| !line.is_empty())
        .map(|line| line.strip_prefix("Goal:").unwrap_or(line).trim().to_owned())
        .unwrap_or_default();
    if first.is_empty() {
        return format!("super-code job {}", place.job);
    }
    let mut chars = first.chars();
    let first: String = chars
        .next()
        .map(|letter| letter.to_uppercase().chain(chars).collect())
        .unwrap_or_default();
    if first.chars().count() <= SUBJECT_LIMIT {
        return first;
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
pub(super) fn message(place: &JobPlace, tallies: &[Tally]) -> String {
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
    text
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
    let committed = git::commit_change(merged, base, &message(place, tallies))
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
