//! Provides the commit that marks a job's validation as met, made by super-code
//! itself when every must passes on the merged tree, to support a checkpoint between
//! validated work and the steps that follow so that it never rests on an agent's choice.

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

/// Only the one-line subject is delegated. A decision runs in a disposable
/// directory and has no authority to stage, commit or publish the change.
fn commit_subject(
    place: &JobPlace,
    store: &Store,
    config: &str,
    merged: &Path,
    base: &str,
) -> Result<(String, String), Error> {
    let fallback = subject(place);
    let purpose = "git-commit";
    let route = configs_of(&place.project)?.resolve(config, purpose)?;
    // Older configs do not opt into an extra vendor call or a new library.
    if route.file == "built-in" || route.agent.skills.is_empty() {
        return Ok((fallback, String::new()));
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
                return Ok((
                    candidate.trim().to_owned(),
                    format!(" Subject by git-commit run {}.", decision.run),
                ));
            }
            decision.run
        }
        Err(Error::NoDecision { run, .. }) => run,
        Err(error) => return Err(error),
    };
    Ok((
        fallback,
        format!(" Used the brief because git-commit run {run} returned no usable subject."),
    ))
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

/// Makes the commit on the job's merged branch and records it: its line for
/// the report, or what the repository's hooks printed when they refused it. A
/// refusal is a failure of the work, like a must that fails on the merged tree.
///
/// # Errors
/// The halt `worktree-failed`, and the errors of the store.
pub(super) fn commit(
    place: &JobPlace,
    store: &Store,
    merged: &Path,
    base: &str,
    tallies: &[Tally],
    config: &str,
) -> Result<Result<String, String>, Error> {
    let branch = format!("super-code/{}/merged", place.job);
    let (title, note) = commit_subject(place, store, config, merged, base)?;
    let text = message(place, &title, tallies, &new_files(place, merged, base));
    // The lead can stop while the checks or commit subject are being prepared.
    if let Some(stop) = store.run_stop(&place.job, None, 0, None)? {
        return Err(super::job_error(&place.job, stop.reason()));
    }
    let committed = git::commit_change(merged, base, &text)
        .map_err(|error| super::merge::worktree_failed(store, &error))?;
    match committed {
        Committed::Done { hash, rewritten } => {
            store.set_validated_commit(&place.job, &hash, &branch)?;
            let mut line = format!("Committed: {hash} on {branch}.{note}");
            if !rewritten.is_empty() {
                line.push_str(&format!(
                    " A hook rewrote {} and they were added.",
                    rewritten.join(", ")
                ));
            }
            Ok(Ok(line))
        }
        Committed::Refused(output) => Ok(Err(output)),
    }
}
