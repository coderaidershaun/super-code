//! Provides prompt fitting for the chosen model, to support clear delegation so that only
//! prompts that need help are rewritten.

mod guard;
mod text;

use std::path::Path;

use serde_json::{Value, json};

use super::config::prompt_notes_of;
use super::decision::{Ask, PURPOSE as CHECK_PURPOSE, cut_label, decide};
use super::run::LABEL_LIMIT;
use crate::config::prompt::{Check, Notes, PromptNotes, Receiver, Severity};
use crate::error::Error;
use crate::store::Store;

/// The purpose whose agent rewrites a prompt that needs improving.
pub(super) const IMPROVE_PURPOSE: &str = "prompt-improve";

/// How `super-code run` fits the prompt of a new sub-agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(super) enum FitMode {
    /// Send the prompt as given.
    None,
    /// Add the fixed texts the notes name for the model, with no model call.
    Append,
    /// Check the prompt with system-1, and on yes have it rewritten.
    Improve,
}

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
    /// The job the fitting is for, so that its runs show under the job.
    pub(in crate::commands) job: Option<&'a str>,
    /// A worker's prompt checks share its admission to the master.
    pub(in crate::commands) generation: Option<i64>,
    /// The step of the workflow, from [`super::decision::step`].
    pub(in crate::commands) step: &'a str,
    /// What is fitted, for the labels: `the request`, `o1 Billing export`.
    pub(in crate::commands) subject: &'a str,
}

/// The notes file and the notes for `receiver`.
fn notes_for(cwd: &Path, receiver: &Receiver) -> Result<(PromptNotes, Notes), Error> {
    let file = prompt_notes_of(cwd)?;
    let notes = file.lookup(receiver);
    Ok((file, notes))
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
    let (_, notes) = notes_for(cwd, receiver)?;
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

fn fallback(prompt: &str, error: Error) -> Fitted {
    let error = format!("{:#}", anyhow::Error::new(error)).replace(['\r', '\n'], " ");
    Fitted::unchanged(
        prompt,
        json!({"how": "failed", "error": error}),
        format!("the prompt check failed, so the prompt goes through unchanged: {error}"),
    )
}

/// The initial request already has a job and an interactive lead. Returning
/// the original task to that lead does not start a model.
pub(in crate::commands) fn initial(
    calls: &Calls<'_>,
    receiver: &Receiver,
    request: &str,
) -> Fitted {
    try_improve(calls, receiver, request).unwrap_or_else(|error| {
        let mut fitted = fallback(request, error);
        if let Some(job) = calls.job {
            fitted.note.push_str(&format!(
                ". The request is saved. If work is blocked, inspect `super-code resume {job}` before continuing"
            ));
        }
        fitted
    })
}

/// An optional check can return an unusable answer. A real interruption
/// must reach the caller before another model is launched.
pub(in crate::commands) fn improve(
    calls: &Calls<'_>,
    receiver: &Receiver,
    prompt: &str,
    delegated: bool,
) -> Result<Fitted, Error> {
    let error = match try_improve(calls, receiver, prompt) {
        Ok(fitted) => return Ok(fitted),
        Err(error) => error,
    };
    if let Error::NoDecision { run, .. } = &error
        && let Some(reason) = calls.store.run(Some(*run))?.interruption
    {
        return Err(Error::NoDecision {
            run: *run,
            reason: format!(
                "the prompt check paused ({}). No worker was launched. Retry the original command after recovery",
                reason.as_str()
            ),
        });
    }
    // Only a failed answer or an unavailable optional route can be skipped.
    // All storage, admission and process failures keep their original type.
    match &error {
        Error::NoDecision { .. }
        | Error::Config(_)
        | Error::NotInstalled { .. }
        | Error::Refused(_)
        | Error::Skills(_)
        | Error::FormatNotSchema { .. } => {}
        Error::Job { .. } | Error::CheckRefused { .. } if delegated => {}
        _ => return Err(error),
    }
    if delegated {
        return Err(Error::CheckRefused {
            reason: format!(
                "the delegated prompt check failed. No worker was launched. Fix the route and retry. {error}"
            ),
        });
    }
    Ok(fallback(prompt, error))
}

/// A delegated worker may start only after its configured prompt checks
/// succeed. Its parent can then retry or choose another supported route.
pub(in crate::commands) fn try_improve(
    calls: &Calls<'_>,
    receiver: &Receiver,
    prompt: &str,
) -> Result<Fitted, Error> {
    let (file, notes) = notes_for(calls.cwd, receiver)?;
    let resolved = &notes.resolved;
    let has_major = notes
        .checks
        .values()
        .any(|check| check.0 == Severity::Major);
    if !has_major {
        let record =
            json!({"how": "unchanged", "improve": false, "resolved": resolved, "reasons": []});
        let note = format!(
            "improve=no for {resolved}: no major check to ask; the prompt goes through unchanged"
        );
        return Ok(Fitted::unchanged(prompt, record, note));
    }

    let check_label = cut_label(
        &format!("does {} need rewriting?", calls.subject),
        LABEL_LIMIT,
    );
    let model = receiver
        .model
        .clone()
        .unwrap_or_else(|| receiver.vendor.as_str().to_owned());
    let improve_label = cut_label(
        &format!("rewrite {} for {model}", calls.subject),
        LABEL_LIMIT,
    );
    let checked = decide(
        calls.cwd,
        calls.store,
        &Ask {
            purpose: CHECK_PURPOSE,
            label: Some(&check_label),
            step: Some(calls.step),
            config: calls.config,
            text: &text::check_request(&notes, prompt, receiver.attended),
            schema: &text::check_schema(&notes),
            retries: 2,
            timeout_seconds: Some(super::decision::CHECK_SECONDS),
            job: calls.job,
            generation: calls.generation,
        },
    )?;
    let reasons: Vec<&str> = checked.answer["reasons"]
        .as_array()
        .map(|reasons| reasons.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let fired: Vec<(&str, &Check)> = reasons
        .iter()
        .filter_map(|id| Some((*id, notes.checks.get(*id)?)))
        .collect();
    let advice: Vec<String> = fired
        .iter()
        .filter(|(_, check)| check.0 == Severity::Advice)
        .map(|(id, check)| format!("{id}: {}", check.1))
        .collect();
    // The yes or no is super-code's own, from the severities of the notes.
    let improve = fired.iter().any(|(_, check)| check.0 == Severity::Major);
    let mut record = json!({
        "how": "unchanged",
        "improve": improve,
        "resolved": resolved,
        "reasons": reasons,
        "check_run": checked.run,
    });
    if checked.answer["improve"].as_bool() != Some(improve) {
        // The model's own yes or no is kept only to measure how often it is wrong.
        record["model_said_improve"] = checked.answer["improve"].clone();
    }
    let verdict = format!(
        "improve={} for {resolved} ({})",
        if improve { "yes" } else { "no" },
        if reasons.is_empty() {
            "no finding".to_owned()
        } else {
            reasons.join(", ")
        }
    );
    let finish = |prompt: &str, record: Value, outcome: String| Fitted {
        prompt: prompt.to_owned(),
        record,
        note: format!("{verdict}: {outcome}"),
        advice: advice.clone(),
    };
    if !improve {
        let outcome = format!("the prompt goes through unchanged (run {})", checked.run);
        return Ok(finish(prompt, record, outcome));
    }

    let majors: Vec<(&str, &Check)> = fired
        .into_iter()
        .filter(|(_, check)| check.0 == Severity::Major)
        .collect();
    let improved = decide(
        calls.cwd,
        calls.store,
        &Ask {
            purpose: IMPROVE_PURPOSE,
            label: Some(&improve_label),
            step: Some(calls.step),
            config: calls.config,
            text: &text::improve_request(&notes, &majors, prompt, receiver.attended),
            schema: &text::improve_schema(),
            retries: 2,
            timeout_seconds: Some(super::decision::CHECK_SECONDS),
            job: calls.job,
            generation: calls.generation,
        },
    )?;
    let runs = format!("runs {} and {}", checked.run, improved.run);
    record["improve_run"] = improved.run.into();
    record["unresolved"] = improved.answer["unresolved"].clone();
    let rewritten = improved.answer["prompt"].as_str().unwrap_or_default();
    if rewritten.split_whitespace().eq(prompt.split_whitespace()) {
        let outcome = format!(
            "the improver left the prompt as it was, so it goes through unchanged ({runs})"
        );
        return Ok(finish(prompt, record, outcome));
    }
    let fixed_texts: Vec<&str> = file.texts().collect();
    if let Some(fault) = guard::fault(prompt, rewritten, &fixed_texts) {
        record["how"] = "kept".into();
        record["guard"] = fault.clone().into();
        let outcome = format!(
            "the improved prompt was thrown away because {fault}; the original goes through ({runs})"
        );
        return Ok(finish(prompt, record, outcome));
    }
    record["how"] = "improved".into();
    Ok(finish(
        rewritten,
        record,
        format!("prompt improved ({runs})"),
    ))
}
