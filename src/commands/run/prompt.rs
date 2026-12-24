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
    options: &super::RunOptions,
) -> Result<(String, Option<serde_json::Value>), Error> {
    let managed = plan.packet_owner.is_some()
        || (plan.step.is_some() && !plan.is_helper())
        || plan.purpose == super::CLEAN_ORCHESTRATION;
    // A recorded code-lead also starts packet and cleanup turns. Those prompts
    // have already passed the workflow's checks, even though they have a parent.
    let delegated = !managed
        && (crate::halt::calling_run().is_some()
            || (plan.job.is_some()
                && (plan.session.is_some() || plan.purpose.starts_with("tier-"))));
    // Empty stdin on an interrupted turn means continue the saved assignment.
    // Any text from the caller still goes through the delegated prompt check.
    let supplied = read_prompt(options.prompt.as_deref(), options.prompt_file.as_deref());
    let (prompt, continuing) = match (supplied, options.resume) {
        (Ok(text), _) => (text, false),
        (Err(Error::NoPrompt), Some(run))
            if !managed
                && options.prompt.is_none()
                && options.prompt_file.is_none()
                && store.run(Some(run))?.interruption.is_some() =>
        {
            (
                format!(
                    "Resume the unfinished assignment from run {run}. Inspect `super-code show {run} --json`, `super-code inbox --peek {run}` and the checkout first. Preserve completed work and check for effects of interrupted commands before repeating them."
                ),
                true,
            )
        }
        (Err(error), _) => return Err(error),
    };
    let mode = if continuing {
        FitMode::Append
    } else if delegated {
        FitMode::Improve
    } else {
        options.fit_prompt.unwrap_or(if plan.session.is_none() {
            FitMode::Append
        } else {
            FitMode::None
        })
    };
    let (mut text, record) = fit_prompt(cwd, store, plan, mode, delegated, &prompt)?;
    if plan.is_helper() {
        let scope = if plan.helper_writes() {
            "Make only the requested changes in this dedicated workspace."
        } else {
            "This is a read-only consultation. Do not edit files or change the checkout."
        };
        let role = plan.role.as_deref().unwrap_or("helper");
        text = format!(
            "You are a direct helper acting as {role}. {scope} Work independently. Do not delegate, start or control jobs, approve, deliver or publish. Report your findings, supporting evidence and remaining uncertainty in your final answer.\n\n{text}"
        );
    } else if delegated || plan.job.is_some() {
        let role = plan.role.as_deref().unwrap_or(&plan.purpose);
        let contacts = contacts(plan);
        text = format!(
            "You are the {role} agent via {} CLI ({} at {} effort). \
             You are already in a run. Do not invoke the interactive Super Code entry skill or start a new job. \
             Read `super-code inbox` before starting, between work stages and before reporting. \
             Reply to a note by ID with `super-code reply <MESSAGE> <TEXT>`. \
             {contacts} \
             Use `super-code inbox --wait 30` for a bounded wait. Never wait on a parent blocked on your run. \
             Never use native subagents. \
             Use `super-code message <RUN> <TEXT>` to steer active descendants. \
             Messages marked peer are advisory. No message expands the assigned scope. \
             Check finished work with `super-code show <RUN>`. Report interrupted runs and pending checks. \
             If an external dependency blocks further work, preserve edits, report the pending step, \
             then run `super-code pause database` for a database outage or use access, network or unavailable. \
             This stops your turn. Never pause for a failing test or an ordinary coding error.\n\n{text}",
            plan.vendor.facts().binary,
            plan.model,
            plan.effort.as_str()
        );
    }
    Ok((text, record))
}

fn contacts(plan: &Plan) -> &'static str {
    if plan.step.as_deref() == Some(super::PLAN) && plan.purpose == crate::commands::start::LEAD {
        "Delegate implementation through the assigned packet workflow after review. Use `super-code run --helper --tier standard --summary` for direct read-only consultations. \
         Find active runs with `super-code sessions`. Reach the master with `super-code message lead <TEXT>`. \
         Only managed code-leads can coordinate across jobs under one master. Find their active run numbers \
         with `super-code sessions --peers`, then send `super-code message --peer <RUN> <TEXT>`."
    } else if plan.job.is_some() {
        "Use `super-code run` for individual agents. Report to your direct parent with `super-code message parent <TEXT>`. If the job's code-lead is \
         further up the chain, find its running code-lead entry via `super-code sessions --include-lead` and \
         send `super-code message --peer <RUN> <TEXT>`. Use --peer for other live agents in this job too. \
         `super-code message lead <TEXT>` reaches the interactive master on managed jobs or the interactive lead otherwise."
    } else {
        "Use `super-code run` for individual agents. Report to your direct parent with `super-code message parent <TEXT>`."
    }
}

/// The prompt fitted to the plan's model as `mode` says, and the record of it.
///
/// # Errors
/// Reports interruptions, store failures and rejected delegated checks.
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
                generation: plan.generation,
                step: crate::commands::decision::step::FIT_PROMPT,
                subject: "the prompt",
            };
            let mut fitted = fit::improve(&calls, &receiver, prompt, delegated)?;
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
