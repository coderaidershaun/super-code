//! Provides `super-code run`, one headless all-permissions run of any vendor's
//! coding-agent CLI, to support vendor-agnostic sub-agents so that an orchestrator
//! learns one command instead of each vendor's flags.

mod child;
mod limits;
mod plan;
pub(in crate::commands) mod prompt;
mod pump;
mod recorder;
mod skill_reads;

use std::io::Write;
use std::path::{Path, PathBuf};

use super::fit::{self, FitMode};
use super::store_options::StoreOptions;
use crate::config::is_purpose_name;
use crate::config::prompt::Receiver;
use crate::error::Error;
use crate::halt;
use crate::skills::{self, SkillsError};
use crate::store::{NewRun, Store};
use crate::vendors::event::{Event, Status};
use crate::vendors::probe::find_on_path;
use crate::vendors::{AnswerSchema, Effort, PROMPT_SLOT, PromptVia, Request, VendorName};
pub(in crate::commands) use plan::{JOB_VARIABLE, Plan};
pub(in crate::commands) use pump::Finished;
use recorder::Recorder;

/// Run the coding agent a purpose is configured for, headless with all permissions; stream and record the run.
#[derive(clap::Args)]
#[command(after_help = "\
The config file .super-code/config-<CONFIG>.yaml gives the purpose its vendor, model, effort
and skills; a purpose it leaves out comes from config-default.yaml. `super-code config list`
shows the purposes. --tier <tier> runs the purpose tier-<tier>: small, standard, strong or
frontier, as policy.md describes them. The caller does not choose the model; --vendor,
--model and --effort override one field each and are recorded as overrides. --skills
replaces the purpose's skills, at most skills_max of config-orchestration.yaml; a skill
the library does not hold refuses the run.

The vendor runs with every permission granted, in --cwd. Run it only where that is safe.

stdout is one JSON object per line, the same shapes for every vendor:
  started      run, purpose, label, config, config_file, vendor, model, effort, skills,
               skills_version, cwd, command (the vendor's command line), overridden
  session      session_id, model (as the vendor reports it)
  text         text (one whole assistant message)
  tool_call    id, name, input
  tool_result  id, output, is_error
  error        message
  result       run, status (completed, failed, killed), exit_code, session_id, model,
               final_message, usage, cost_usd, duration_ms
usage counts tokens: input_tokens (cached ones left out), output_tokens, cache_read_tokens,
cache_write_tokens, reasoning_tokens (part of output_tokens). null = the vendor did not say.

Exit status: 0 when the run completed, 1 when it failed or was killed or refused.
A model or effort the vendor cannot run exactly is refused before anything starts.")]
pub struct RunOptions {
    /// What the agent is for: a purpose of the config, such as code-lead [not needed with --resume or --tier]
    #[arg(long, required_unless_present_any = ["resume", "tier"], value_parser = purpose_name)]
    purpose: Option<String>,

    /// The tier of model to run: small, standard, strong or frontier
    #[arg(long, conflicts_with_all = ["purpose", "resume"], value_parser = tier_name)]
    tier: Option<String>,

    /// The skills to give the agent, comma-separated, in place of the purpose's
    #[arg(
        long,
        value_delimiter = ',',
        value_name = "SKILL,..",
        conflicts_with = "resume"
    )]
    skills: Option<Vec<String>>,

    /// The config to read the purpose from [default: default]
    #[arg(long, value_name = "NAME", conflicts_with = "resume")]
    config: Option<String>,

    /// A few words that tell this agent from others of the same purpose
    #[arg(long, value_parser = short_label)]
    label: Option<String>,

    /// Override the config's vendor
    #[arg(long, value_enum)]
    vendor: Option<VendorName>,

    /// Override the config's model, in the vendor's own naming
    #[arg(long)]
    model: Option<String>,

    /// Override the config's effort
    #[arg(long, value_enum)]
    effort: Option<Effort>,

    /// The directory the agent works in [default: the current directory]
    #[arg(long, value_name = "DIR")]
    cwd: Option<PathBuf>,

    /// Read the prompt from this file
    #[arg(long, value_name = "FILE", conflicts_with = "prompt")]
    prompt_file: Option<PathBuf>,

    /// Continue the vendor session of this recorded run, with its purpose, vendor,
    /// model, effort and directory
    #[arg(long, value_name = "RUN")]
    resume: Option<i64>,

    /// Run even when the vendor may not apply the model or effort exactly; the
    /// reason is printed as a warning and recorded
    #[arg(long)]
    allow_inexact: bool,

    /// Stop the run when it takes longer than this
    #[arg(long, value_name = "SECONDS")]
    timeout: Option<u64>,

    /// How the prompt of a new session is fitted to its model: none; append, the
    /// fixed texts that config-prompt.yaml names for the model, with no model call;
    /// or improve, a check by system-1 and on yes a rewrite by prompt-improve
    /// [default: append]
    #[arg(long, value_enum, value_name = "HOW")]
    fit_prompt: Option<FitMode>,

    #[command(flatten)]
    store: StoreOptions,

    /// The prompt; with `-` or no prompt it is read from stdin
    prompt: Option<String>,
}

/// The most characters a label may have: it must fit one line of `super-code watch`.
pub const LABEL_LIMIT: usize = 40;

pub(in crate::commands) fn short_label(text: &str) -> Result<String, String> {
    let length = text.chars().count();
    if length > LABEL_LIMIT {
        return Err(format!(
            "a label has at most {LABEL_LIMIT} characters; this one has {length}"
        ));
    }
    if text.trim().is_empty() || text.contains(|c: char| c.is_control()) {
        return Err("a label is a few words on one line".to_owned());
    }
    Ok(text.to_owned())
}

fn tier_name(text: &str) -> Result<String, String> {
    if crate::config::TIERS.contains(&text) {
        return Ok(text.to_owned());
    }
    Err(format!(
        "a tier is one of: {}",
        crate::config::TIERS.join(", ")
    ))
}

fn purpose_name(text: &str) -> Result<String, String> {
    if is_purpose_name(text) {
        return Ok(text.to_owned());
    }
    Err("a purpose is lowercase words joined by hyphens, such as code-clean-prune".to_owned())
}

/// # Errors
/// [`Error::RunFailed`] when the run did not complete, and the errors of
/// reading the prompt, of [`plan::plan`] and of [`execute`].
pub fn run(cwd: &Path, options: RunOptions) -> Result<(), Error> {
    let prompt = prompt::read_prompt(options.prompt.as_deref(), options.prompt_file.as_deref())?;
    let store = options.store.open(cwd)?;
    // The fitting below never fails, so a halt must be met here, not in it.
    crate::halt::refuse_if_open(&store)?;
    let plan = plan::plan(cwd, &options, &store)?;
    limits::refuse_too_many_skills(cwd, options.skills.as_deref())?;
    limits::refuse_past_the_clean_up_cap(cwd, &store)?;
    if let Some(given) = &options.skills {
        // The caller's mistake, not the project's: a refusal, not a halt.
        skills::check_names(given)?;
    }
    refuse_if_packet_ended(&store, &plan)?;
    let fit_mode = options.fit_prompt.unwrap_or(FitMode::Append);
    let (prompt, prompt_fit) = match &plan.session {
        // A resumed session was fitted when it started.
        Some(_) => (prompt, None),
        None => fit_prompt(cwd, &store, &plan, fit_mode, &prompt)?,
    };
    let finished = execute(Execution {
        store: &store,
        plan,
        prompt,
        allow_inexact: options.allow_inexact,
        prints_events: true,
        timeout_seconds: options.timeout,
        resumed_from: options.resume,
        answer_schema: None,
        prompt_fit,
    })?;
    if finished.status == Status::Completed {
        return Ok(());
    }
    Err(Error::RunFailed {
        run: finished.run,
        status: finished.status.as_str(),
    })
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
                step: super::decision::step::FIT_PROMPT,
                subject: "the prompt",
            };
            let fitted = fit::improve(&calls, &receiver, prompt);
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

/// One settled run with its prompt and how it reports.
pub(in crate::commands) struct Execution<'a> {
    pub(in crate::commands) store: &'a Store,
    pub(in crate::commands) plan: Plan,
    pub(in crate::commands) prompt: String,
    pub(in crate::commands) allow_inexact: bool,
    pub(in crate::commands) prints_events: bool,
    pub(in crate::commands) timeout_seconds: Option<u64>,
    pub(in crate::commands) resumed_from: Option<i64>,
    pub(in crate::commands) answer_schema: Option<AnswerSchema<'a>>,
    pub(in crate::commands) prompt_fit: Option<serde_json::Value>,
}

/// Checks the plan, fetches its skills, records the run and drives the vendor
/// to the end.
///
/// # Errors
/// [`Error::Refused`] when the vendor cannot run the model and effort exactly,
/// [`Error::Skills`], [`Error::NotInstalled`], [`Error::Spawn`], the errors of
/// the store, and [`Error::Stdout`].
pub(in crate::commands) fn execute(execution: Execution<'_>) -> Result<Finished, Error> {
    let Execution {
        store,
        plan,
        prompt,
        ..
    } = execution;
    halt::refuse_if_open(store)?;
    let request = Request {
        model: Some(&plan.model),
        effort: Some(plan.effort),
        cwd: &plan.cwd,
        session: plan.session.as_deref(),
        answer_schema: execution.answer_schema,
        no_subagents: [ORCHESTRATION, CLEAN_ORCHESTRATION].contains(&plan.purpose.as_str()),
    };

    let inexact = match plan.vendor.check(&request) {
        Ok(()) => None,
        Err(refusal) if execution.allow_inexact => Some(refusal.reason()),
        Err(refusal) => return Err(Error::Refused(refusal)),
    };
    if let Some(reason) = &inexact {
        // The reason is also in the run's record, so a stderr that cannot be
        // written to loses nothing.
        let _ = writeln!(std::io::stderr(), "warning: {reason}; running anyway");
    }

    let facts = plan.vendor.facts();
    if find_on_path(facts.binary).is_none() {
        return Err(Error::NotInstalled {
            binary: facts.binary,
            title: facts.title,
        });
    }

    // A resumed session has read its skills; only a new one is handed them.
    let ingested = match plan.session {
        Some(_) => None,
        None => skills::ingest(&plan.cwd, &plan.skills)
            .map_err(|error| no_skills(store, &plan, error))?,
    };
    let prompt = match &ingested {
        Some(ingested) => ingested.preface() + &prompt,
        None => prompt,
    };
    let skill_files = ingested
        .as_ref()
        .map(|ingested| (ingested.dir.display().to_string(), ingested.skills.clone()));
    let skills_version = ingested
        .map(|ingested| ingested.version)
        .or(plan.skills_version.clone());

    let invocation = plan.vendor.invocation(&request);
    let mut command = vec![facts.binary.to_owned()];
    command.extend(invocation.args.iter().cloned());
    let vendor_name = plan.vendor.name().as_str();
    let cwd_text = plan.cwd.display().to_string();
    // The record names the packet by its key, not by its folder.
    let packet = match &plan.packet {
        Some(dir) => store.packet_by_dir(dir)?,
        None => None,
    };
    let run = store.start_run(&NewRun {
        purpose: &plan.purpose,
        label: plan.label.as_deref(),
        config: &plan.config,
        config_file: &plan.config_file,
        overridden: plan.overridden.clone(),
        skills: &plan.skills,
        skills_version: skills_version.as_deref(),
        vendor: vendor_name,
        model: &plan.model,
        effort: plan.effort.as_str(),
        inexact: inexact.as_deref(),
        prompt: &prompt,
        cwd: &cwd_text,
        command: &command,
        resumed_from: execution.resumed_from,
        parent: halt::calling_run(),
        job: packet
            .as_ref()
            .map(|packet| packet.job.as_str())
            .or(plan.job.as_deref()),
        packet: packet.as_ref().map(|packet| packet.id.as_str()),
        step: plan.step.as_deref(),
    })?;
    let recorder = Recorder {
        store,
        run,
        prints_events: execution.prints_events,
    };
    recorder.emit(&Event::Started {
        run,
        purpose: plan.purpose.clone(),
        label: plan.label.clone(),
        config: plan.config.clone(),
        config_file: plan.config_file.clone(),
        vendor: vendor_name,
        model: plan.model.clone(),
        effort: plan.effort,
        overridden: plan.overridden.clone(),
        skills: plan.skills.clone(),
        skills_version,
        cwd: cwd_text,
        command,
        resumed_from: execution.resumed_from,
        inexact,
        prompt_fit: execution.prompt_fit.map(Box::new),
    })?;

    let mut args = invocation.args;
    let stdin = match invocation.prompt_via {
        PromptVia::Stdin => Some(prompt),
        PromptVia::Argument(index) => {
            args[index] = args[index].replace(PROMPT_SLOT, &prompt);
            None
        }
    };
    let launch = pump::Launch {
        binary: facts.binary,
        args,
        cwd: &plan.cwd,
        stdin,
        env_remove: invocation.env_remove,
        env_set: environment(store, run, &plan),
        timeout_seconds: execution.timeout_seconds,
        packet: plan.packet.as_deref(),
        skills: skill_files,
    };
    // A run that lost the store has stopped its agent; the note makes the
    // next command that reaches the store record why.
    let finished = pump::run_to_end(&launch, plan.vendor.normaliser(), &recorder)
        .inspect_err(|error| store.note_lost_run(run, error))?;
    match finished.halted {
        Some(halt) => Err(Error::Halted {
            code: halt.code,
            message: halt.message,
        }),
        None => Ok(finished),
    }
}

/// The purpose of a build's orchestrators. Its runs, and the clean-up
/// orchestrator's, have their vendor's own sub-agent tool turned off, so that
/// every agent they start goes through `super-code run`.
pub(in crate::commands) const ORCHESTRATION: &str = "code-orchestration";
pub(in crate::commands) use super::packets::clean::CLEAN_ORCHESTRATION;

/// A packet whose must is blocked, or whose request was stopped, starts
/// nothing; and a folder of a packet holds one writer at a time.
fn refuse_if_packet_ended(store: &Store, plan: &Plan) -> Result<(), Error> {
    let Some(dir) = &plan.packet else {
        return Ok(());
    };
    let Some(packet) = store.packet_by_dir(dir)? else {
        return Ok(());
    };
    if packet.status == "blocked" || packet.status == "stopped" {
        return Err(Error::CheckRefused {
            reason: format!(
                "packet {} of job {} is {}; it starts nothing more",
                packet.id, packet.job, packet.status
            ),
        });
    }
    // The orchestrator only reads its worktree; every other run there writes.
    if plan.purpose == ORCHESTRATION || plan.session.is_some() {
        return Ok(());
    }
    store.close_abandoned_runs()?;
    let cwd = plan.cwd.display().to_string();
    let writer = store
        .runs_of_packet(&packet.job, &packet.id)?
        .into_iter()
        .find(|run| run.status == "running" && run.cwd == cwd && run.purpose != ORCHESTRATION);
    match writer {
        None => Ok(()),
        Some(run) => Err(Error::CheckRefused {
            reason: format!(
                "run {} writes in {cwd} already; give each parallel writer its own worktree \
                 with `super-code tree new`",
                run.run
            ),
        }),
    }
}

/// What the agent and every tool it starts are told: its own run, so a run it
/// starts names it as parent; the database and project, so they all record in
/// one place; and the job and packet it works for.
fn environment(store: &Store, run: i64, plan: &Plan) -> Vec<(String, String)> {
    let mut set = vec![(halt::RUN_VARIABLE.to_owned(), run.to_string())];
    for (name, value) in store.child_environment() {
        set.push((name.to_owned(), value));
    }
    if let Some(job) = &plan.job {
        set.push((plan::JOB_VARIABLE.to_owned(), job.clone()));
    }
    if let Some(packet) = &plan.packet {
        set.push((plan::PACKET_VARIABLE.to_owned(), packet.clone()));
    }
    set
}

/// A skill that cannot be had is a fault of the workflow, not of the work: the
/// config names something the library does not give. In a job that is a halt,
/// so every agent of the job stops; a run of no job only refuses, and leaves
/// nothing to clear.
fn no_skills(store: &Store, plan: &Plan, error: SkillsError) -> Error {
    if plan.job.is_none() {
        return error.into();
    }
    let code = match error {
        SkillsError::UnknownSkill { .. } | SkillsError::NotInstalled { .. } => halt::SKILL_MISSING,
        _ => halt::SKILLS_FAILED,
    };
    halt::raise(store, code, &error.to_string())
}
