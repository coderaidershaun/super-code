//! Provides the step that fits a prompt to the agent that receives it, to support
//! models that read prompts differently so that a vague prompt is improved for its
//! reader and a clear one goes through unchanged.

mod guard;
mod text;

use std::path::Path;

use serde_json::{Value, json};

use super::config::prompt_notes_of;
use super::decision::{Ask, PURPOSE as CHECK_PURPOSE, decide};
use crate::config::prompt::{Notes, PromptNotes, Receiver, Severity};
use crate::error::Error;
use crate::store::Store;

/// The purpose whose agent rewrites a prompt that needs improving.
pub const IMPROVE_PURPOSE: &str = "prompt-improve";

/// How `super-code run` fits the prompt of a new sub-agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum FitMode {
    /// Send the prompt as given.
    None,
    /// Add the fixed texts the notes name for the model, with no model call.
    Append,
    /// Check the prompt with system-1, and on yes have it rewritten.
    Improve,
}

/// What `run` does when the caller does not say; one place to change it.
pub const RUN_DEFAULT: FitMode = FitMode::Append;

/// The prompt to send, and what was done to it.
pub(in crate::commands) struct Fitted {
    pub(in crate::commands) prompt: String,
    /// A JSON object for the run's record; `how` says what happened.
    pub(in crate::commands) record: Value,
    /// One line for stderr, for the person or agent who called.
    pub(in crate::commands) note: String,
    /// Advice of the check, one line each.
    pub(in crate::commands) advice: Vec<String>,
}

impl Fitted {
    fn unchanged(prompt: &str, record: Value, note: String) -> Fitted {
        Fitted {
            prompt: prompt.to_owned(),
            record,
            note,
            advice: Vec::new(),
        }
    }

    pub(in crate::commands) fn is_improved(&self) -> bool {
        self.record["how"] == "improved"
    }
}

/// Where the model calls of the step run and are recorded.
pub(in crate::commands) struct Calls<'a> {
    pub(in crate::commands) cwd: &'a Path,
    pub(in crate::commands) store: &'a Store,
    pub(in crate::commands) config: &'a str,
}

/// The notes for `receiver`, or why there are none, as a note for stderr.
fn notes_for(
    cwd: &Path,
    receiver: &Receiver,
) -> Result<Result<(PromptNotes, Notes), String>, Error> {
    let notes = prompt_notes_of(cwd)?;
    match notes.lookup(receiver) {
        Some(found) => Ok(Ok((notes, found))),
        None => Ok(Err(format!(
            "config-prompt.yaml has no notes for vendor {}; the prompt goes through unchanged",
            receiver.vendor.as_str()
        ))),
    }
}

/// Adds the fixed texts of the notes to the end of `prompt`, with no model call.
/// A text whose first sentence the prompt holds already is not added again.
///
/// # Errors
/// The errors of reading the notes file.
pub(in crate::commands) fn append(
    cwd: &Path,
    receiver: &Receiver,
    prompt: &str,
) -> Result<Fitted, Error> {
    let (_, notes) = match notes_for(cwd, receiver)? {
        Ok(found) => found,
        Err(note) => return Ok(Fitted::unchanged(prompt, json!({"how": "no-notes"}), note)),
    };
    let added: Vec<&String> = notes
        .append
        .iter()
        .filter(|text| !prompt.contains(guard::first_sentence(text)))
        .collect();
    let record = json!({"how": "appended", "resolved": notes.resolved, "texts": added.len()});
    let note = format!(
        "appended {} fixed text(s) for {}",
        added.len(),
        notes.resolved
    );
    let mut fitted = prompt.trim_end().to_owned();
    for text in added {
        fitted = format!("{fitted}\n\n{text}");
    }
    Ok(Fitted {
        prompt: fitted,
        record,
        note,
        advice: Vec::new(),
    })
}

/// Checks `prompt` with the system-1 model and, when a major check fires,
/// has the improver rewrite it. Never fails: when a step cannot be done the
/// prompt goes through unchanged and the note says why.
pub(in crate::commands) fn improve(calls: &Calls<'_>, receiver: &Receiver, prompt: &str) -> Fitted {
    match try_improve(calls, receiver, prompt) {
        Ok(fitted) => fitted,
        Err(error) => {
            let error = format!("{:#}", anyhow::Error::new(error)).replace(['\r', '\n'], " ");
            Fitted::unchanged(
                prompt,
                json!({"how": "failed", "error": error}),
                format!("the prompt check failed, so the prompt goes through unchanged: {error}"),
            )
        }
    }
}

fn try_improve(calls: &Calls<'_>, receiver: &Receiver, prompt: &str) -> Result<Fitted, Error> {
    let (file, notes) = match notes_for(calls.cwd, receiver)? {
        Ok(found) => found,
        Err(note) => return Ok(Fitted::unchanged(prompt, json!({"how": "no-notes"}), note)),
    };
    let has_major = notes
        .checks
        .values()
        .any(|check| check.0 == Severity::Major);
    if !has_major {
        let record = json!({"how": "unchanged", "resolved": notes.resolved, "reasons": []});
        let note = format!(
            "no major check for {}; the prompt goes through unchanged",
            notes.resolved
        );
        return Ok(Fitted::unchanged(prompt, record, note));
    }

    let checked = decide(
        calls.cwd,
        calls.store,
        &Ask {
            purpose: CHECK_PURPOSE,
            label: Some("prompt check"),
            config: calls.config,
            text: &text::check_request(&notes, prompt, receiver.attended),
            schema: &text::check_schema(&notes),
            retries: 2,
            timeout_seconds: None,
        },
    )?;
    let reasons: Vec<&str> = checked.answer["reasons"]
        .as_array()
        .map(|reasons| reasons.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let fired: Vec<(&str, &crate::config::prompt::Check)> = reasons
        .iter()
        .filter_map(|id| Some((*id, notes.checks.get(*id)?)))
        .collect();
    let advice: Vec<String> = fired
        .iter()
        .filter(|(_, check)| check.0 == Severity::Advice)
        .map(|(id, check)| format!("{id}: {}", check.1))
        .collect();
    let improve = fired.iter().any(|(_, check)| check.0 == Severity::Major);
    let mut record = json!({
        "how": "unchanged",
        "resolved": notes.resolved,
        "reasons": reasons,
        "check_run": checked.run,
    });
    if checked.answer["improve"].as_bool() != Some(improve) {
        // The model's own yes or no is kept only to measure how often it is wrong.
        record["model_said_improve"] = checked.answer["improve"].clone();
    }
    if !improve {
        let note = format!(
            "prompt checked for {}: no major finding, so it goes through unchanged (run {})",
            notes.resolved, checked.run
        );
        return Ok(Fitted {
            prompt: prompt.to_owned(),
            record,
            note,
            advice,
        });
    }

    let findings: Vec<(&str, &crate::config::prompt::Check)> = fired
        .into_iter()
        .filter(|(_, check)| check.0 != Severity::Advice)
        .collect();
    let improved = decide(
        calls.cwd,
        calls.store,
        &Ask {
            purpose: IMPROVE_PURPOSE,
            label: Some("prompt improve"),
            config: calls.config,
            text: &text::improve_request(&notes, &findings, prompt, receiver.attended),
            schema: &text::improve_schema(),
            retries: 2,
            timeout_seconds: None,
        },
    )?;
    record["improve_run"] = improved.run.into();
    record["unresolved"] = improved.answer["unresolved"].clone();
    let rewritten = improved.answer["prompt"].as_str().unwrap_or_default();
    if rewritten.split_whitespace().eq(prompt.split_whitespace()) {
        let note = format!(
            "the improver left the prompt as it was, so it goes through unchanged (runs {} and {})",
            checked.run, improved.run
        );
        return Ok(Fitted {
            prompt: prompt.to_owned(),
            record,
            note,
            advice,
        });
    }
    let fixed_texts: Vec<&str> = file.texts().collect();
    if let Some(fault) = guard::fault(prompt, rewritten, &fixed_texts) {
        record["how"] = "kept".into();
        record["guard"] = fault.clone().into();
        let note = format!(
            "the improved prompt was thrown away because {fault}; the original goes through (runs {} and {})",
            checked.run, improved.run
        );
        return Ok(Fitted {
            prompt: prompt.to_owned(),
            record,
            note,
            advice,
        });
    }
    record["how"] = "improved".into();
    let note = format!(
        "prompt improved for {} ({}); runs {} and {}",
        notes.resolved,
        reasons.join(", "),
        checked.run,
        improved.run
    );
    Ok(Fitted {
        prompt: rewritten.to_owned(),
        record,
        note,
        advice,
    })
}
