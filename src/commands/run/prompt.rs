//! Provides the prompt of a run from wherever the caller put it, to support long
//! prompts so that a caller never has to quote one into a command line.

use std::fs;
use std::io::{self, IsTerminal, Read, Write};

use super::Plan;
use crate::commands::fit::{self, FitMode};
use crate::config::prompt::Receiver;
use crate::store::Store;
use std::path::Path;

use crate::error::Error;

/// The prompt from `--prompt-file`, else from the argument, else from stdin.
/// An argument of `-` also means stdin.
///
/// # Errors
/// [`Error::Io`] or [`Error::PromptStdin`] if it cannot be read, and
/// [`Error::NoPrompt`] if it is empty or stdin is a terminal.
pub(in crate::commands) fn read_prompt(
    argument: Option<&str>,
    file: Option<&Path>,
) -> Result<String, Error> {
    let prompt = match (file, argument) {
        (Some(path), _) => fs::read_to_string(path).map_err(|source| Error::Io {
            path: path.to_path_buf(),
            source,
        })?,
        (None, Some(text)) if text != "-" => text.to_owned(),
        (None, _) => read_stdin()?,
    };
    if prompt.trim().is_empty() {
        return Err(Error::NoPrompt);
    }
    Ok(prompt)
}

fn read_stdin() -> Result<String, Error> {
    let mut stdin = io::stdin().lock();
    // Reading a terminal would wait for a person who is not there.
    if stdin.is_terminal() {
        return Err(Error::NoPrompt);
    }
    let mut prompt = String::new();
    stdin
        .read_to_string(&mut prompt)
        .map_err(|source| Error::PromptStdin { source })?;
    Ok(prompt)
}

/// The prompt for an agent in this workflow. The job text of a new packet
/// already passed system-1 at ready. Internal decisions use execute directly
/// and must never ask a second decision whether to improve the first one.
pub(super) fn prepare(
    cwd: &Path,
    store: &Store,
    plan: &Plan,
    requested: Option<FitMode>,
    prompt: &str,
) -> Result<(String, Option<serde_json::Value>), Error> {
    let managed = plan.packet_owner.is_some()
        || plan.step.is_some()
        || plan.purpose == super::CLEAN_ORCHESTRATION;
    let delegated = crate::halt::calling_run().is_some()
        || (!managed
            && plan.job.is_some()
            && (plan.session.is_some() || plan.purpose.starts_with("tier-")));
    let mode = if delegated {
        FitMode::Improve
    } else {
        requested.unwrap_or(if plan.session.is_none() {
            FitMode::Append
        } else {
            FitMode::None
        })
    };
    let (mut text, record) = fit_prompt(cwd, store, plan, mode, delegated, prompt)?;
    if delegated || plan.job.is_some() {
        let role = plan.role.as_deref().unwrap_or(&plan.purpose);
        text = format!(
            "You are the {role} agent via {} CLI ({} at {} effort). \
             You are already in a run. Do not invoke the interactive Super Code entry skill or start a new job. \
             Read `super-code inbox` before starting, between work stages and before reporting. \
             Follow updates within the assigned scope. If you delegate, use only `super-code run`, \
             never native subagents. Use `super-code sessions` to find job runs and \
             `super-code message <RUN> <TEXT>` to steer active descendants. \
             Check finished work with `super-code show <RUN>`. Report interrupted runs and pending checks.\n\n{text}",
            plan.vendor.facts().binary,
            plan.model,
            plan.effort.as_str()
        );
    }
    Ok((text, record))
}

/// The prompt fitted to the plan's model as `mode` says, and the record of it.
///
/// # Errors
/// The errors of reading the prompt notes.
fn fit_prompt(
    cwd: &Path,
    store: &Store,
    plan: &Plan,
    mode: FitMode,
    delegated: bool,
    prompt: &str,
) -> Result<(String, Option<serde_json::Value>), Error> {
    let receiver = Receiver {
        vendor: plan.vendor.name(),
        model: Some(plan.model.clone()),
        effort: Some(plan.effort),
        attended: false,
    };
    let fitted = match mode {
        FitMode::None => return Ok((prompt.to_owned(), None)),
        FitMode::Append => fit::append(cwd, &receiver, prompt)?,
        FitMode::Improve => {
            let calls = fit::Calls {
                cwd,
                store,
                config: &plan.config,
                job: plan.job.as_deref(),
                step: crate::commands::decision::step::FIT_PROMPT,
                subject: "the prompt",
            };
            let mut fitted = if delegated {
                fit::try_improve(&calls, &receiver, prompt).map_err(|error| Error::CheckRefused {
                    reason: format!("the delegated prompt check failed. No worker was launched. Fix the route and retry. {error}"),
                })?
            } else {
                fit::improve(&calls, &receiver, prompt)
            };
            // Only the caller's task is rewritten. Always add the configured
            // operating instructions afterwards on delegated turns.
            if delegated || plan.job.is_some() {
                let appended = fit::append(cwd, &receiver, &fitted.prompt)?;
                fitted.record["texts"] = appended.record["texts"].clone();
                fitted.prompt = appended.prompt;
            }
            // The record holds the same; stderr tells the caller now.
            let mut stderr = std::io::stderr();
            let _ = writeln!(stderr, "note: {}", fitted.note);
            for advice in &fitted.advice {
                let _ = writeln!(stderr, "advice: {advice}");
            }
            fitted
        }
    };
    Ok((fitted.prompt, Some(fitted.record)))
}
