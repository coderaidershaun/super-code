//! Provides a single command for headless agent runs, to support multiple providers so that the
//! orchestrator can delegate and resume work consistently.

mod checkpoint;
mod child;
mod limits;
mod plan;
mod prompt;
mod pump;
mod recorder;
mod roster;
mod skill_reads;

use std::io::Write;
use std::path::{Path, PathBuf};

use super::fit::FitMode;
use super::store_options::StoreOptions;
use crate::config::is_purpose_name;

use crate::error::Error;
use crate::halt;
use crate::skills::{self, SkillsError};
use crate::store::{NewRun, Store};
use crate::vendors::event::{Event, Status};
use crate::vendors::probe::find_on_path;
use crate::vendors::{AnswerSchema, Effort, PROMPT_SLOT, PromptVia, Request, VendorName};
pub(in crate::commands) use checkpoint::{Checkpoint, read_record, save_bytes, save_record};
pub(in crate::commands) use child::this_binary;
pub(in crate::commands) use limits::clean_up_above;
pub(in crate::commands) use plan::{JOB_VARIABLE, MEND, Plan, RESOLVE, inherited_packet};
pub(in crate::commands) use prompt::read_prompt;
pub(in crate::commands) use pump::Finished;
pub(in crate::commands) use recorder::Output;
use recorder::Recorder;
pub(in crate::commands) use roster::{
    attempt, family, handoff, interrupted, require_idle, writers_idle,
};

/// Run the coding agent a purpose is configured for, headless with all permissions; stream and record the run.
#[derive(clap::Args)]
#[command(after_help = "\
The config file .super-code/config-<CONFIG>.yaml gives the purpose its vendor, model, effort
and skills; a purpose it leaves out comes from config-default.yaml. `super-code config list`
shows the purposes. --tier <tier> runs the purpose tier-<tier>: small, standard, strong or
frontier, as policy.md describes them, or challenger: tier-challenger when a config names it
(a top model of another family), else tier-frontier. The caller does not choose the model; --vendor,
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
               final_message, usage, cost_usd, duration_ms, interruption (when limited)
usage counts tokens: input_tokens (cached ones left out), output_tokens, cache_read_tokens,
cache_write_tokens, reasoning_tokens (part of output_tokens). null = the vendor did not say.

Exit status: 0 when the run completed, 1 when it failed or was killed or refused.
A model or effort the vendor cannot run exactly is refused before anything starts.")]
pub struct RunOptions {
    /// What the agent is for: a purpose of the config, such as code-lead [not needed with --resume or --tier]
    #[arg(long, required_unless_present_any = ["resume", "tier"], value_parser = purpose_name)]
    purpose: Option<String>,

    /// The tier of model to run: small, standard, strong, frontier or challenger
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

    /// The config to read the purpose from [default: inherited or local selection]
    #[arg(long, value_name = "NAME", conflicts_with = "resume")]
    config: Option<String>,

    /// A few words that tell this agent from others of the same purpose
    #[arg(long, value_parser = short_label)]
    label: Option<String>,

    /// The part this agent plays in the pattern
    #[arg(long, value_parser = ["critic", "challenger", "reader", "candidate"])]
    role: Option<String>,

    /// Why this run, in one line of at most 160 characters; recorded beside it
    #[arg(long, value_parser = crate::commands::orchestration::short_reason)]
    why: Option<String>,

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
    #[arg(long, value_name = "RUN", conflicts_with = "purpose")]
    resume: Option<i64>,

    /// Continue the recorded assignment in a fresh session (automatic for a full context)
    #[arg(long, requires = "resume")]
    fresh: bool,

    /// Expected previous owner of the packet, or zero for the first launch
    #[arg(long, hide = true)]
    packet_owner: Option<i64>,

    /// Last run before the CLI saved this repair or cleanup assignment.
    #[arg(long, hide = true, conflicts_with = "packet_owner")]
    checkpoint_after: Option<i64>,

    /// Run even when the vendor may not apply the model or effort exactly; the
    /// reason is printed as a warning and recorded
    #[arg(long)]
    allow_inexact: bool,

    /// Print only started, session, error and result. `show --events` keeps the full stream
    #[arg(long)]
    summary: bool,

    /// Stop the run when it takes longer than this
    #[arg(long, value_name = "SECONDS")]
    timeout: Option<u64>,

    /// How a standalone prompt is fitted to its model: none; append, the
    /// fixed texts that config-prompt.yaml names for the model, with no model call;
    /// or improve, a check by system-1 and on yes a rewrite by prompt-improve
    /// [default: append for a new session]. Agent-to-agent prompts always use improve.
    #[arg(long, value_enum, value_name = "HOW")]
    fit_prompt: Option<FitMode>,

    #[command(flatten)]
    store: StoreOptions,

    /// The step of an agent super-code starts itself: mend or resolve
    #[arg(long, hide = true, value_parser = plan::program_step, conflicts_with = "resume")]
    step: Option<String>,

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
    if crate::config::TIERS.contains(&text) || text == crate::config::CHALLENGER {
        return Ok(text.to_owned());
    }
    Err(format!(
        "a tier is one of: {}, {}",
        crate::config::TIERS.join(", "),
        crate::config::CHALLENGER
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
/// reading the prompt, choosing the route and starting the vendor.
pub fn run(cwd: &Path, options: RunOptions) -> Result<(), Error> {
    let prompt = prompt::read_prompt(options.prompt.as_deref(), options.prompt_file.as_deref())?;
    let store = options.store.open(cwd)?;
    let cwd = super::profile::project(cwd, &store);
    // Refuse halted work before spending a model call on its prompt.
    crate::halt::refuse_if_open(&store)?;
    let plan = plan::plan(cwd, &options, &store)?;
    limits::refuse_too_many_skills(cwd, options.skills.as_deref())?;
    drop(limits::cleanup_writer(&store, &plan)?);
    if let Some(given) = &options.skills {
        // The caller's mistake, not the project's: a refusal, not a halt.
        skills::check_names(given)?;
    }
    limits::refuse_if_packet_ended(&store, &plan)?;
    let (prompt, prompt_fit) = prompt::prepare(cwd, &store, &plan, options.fit_prompt, &prompt)?;
    let prompt = match options.resume {
        Some(id) if plan.session.is_none() => format!(
            "Continue run {id} in a fresh session. Read `super-code show {id} --json` for the prior assignment and report, inspect the checkout, and preserve completed work.\n\n{prompt}"
        ),
        _ => prompt,
    };
    let finished = execute(Execution {
        store: &store,
        plan,
        prompt,
        allow_inexact: options.allow_inexact,
        output: if options.summary {
            Output::Summary
        } else {
            Output::All
        },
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

/// One settled run with its prompt and how it reports.
pub(in crate::commands) struct Execution<'a> {
    pub(in crate::commands) store: &'a Store,
    pub(in crate::commands) plan: Plan,
    pub(in crate::commands) prompt: String,
    pub(in crate::commands) allow_inexact: bool,
    pub(in crate::commands) output: Output,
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
        no_subagents: plan.job.is_some()
            || halt::calling_run().is_some()
            || [ORCHESTRATION, CLEAN_ORCHESTRATION].contains(&plan.purpose.as_str()),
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
        Some(ingested) if execution.answer_schema.is_some() => ingested.inline()? + &prompt,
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
    // Recheck admission after fitting the prompt and fetching skills. A
    // worker may have entered or finished this packet in the meantime.
    let admission = limits::admit(store, &plan, execution.resumed_from)?;
    let packet = &plan.packet;
    let run = store.register_run(
        &NewRun {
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
            session: plan.session.as_deref(),
            resumed_from: execution.resumed_from,
            parent: halt::calling_run(),
            job: packet
                .as_ref()
                .map(|packet| packet.job.as_str())
                .or(plan.job.as_deref()),
            packet: packet.as_ref().map(|packet| packet.id.as_str()),
            step: plan.step.as_deref(),
            skills_from: &plan.skills_from,
            role: plan.role.as_deref(),
            why: plan.why.as_deref(),
        },
        packet.as_ref().filter(|_| plan.packet_owner.is_some()),
    )?;
    drop(admission);
    // The first new agent of a packet started after a step-up was told takes it:
    // a resume is rung 1 of the ladder, below every step-up.
    if let Some(packet) = packet
        && plan.step.is_none()
        && plan.purpose != ORCHESTRATION
        && execution.resumed_from.is_none()
    {
        store.take_step_up(&packet.job, &packet.id, run)?;
    }
    let cost_before = match &plan.session {
        Some(session) if facts.cost_is_session_total => {
            let before = recorder::session_cost(store, execution.resumed_from, session)?;
            Some((session.as_str(), before))
        }
        _ => None,
    };
    let recorder = Recorder {
        store,
        run,
        output: execution.output,
        cost_before,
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
        env_set: environment(store, run, &plan)?,
        timeout_seconds: execution.timeout_seconds,
        packet: plan.packet.as_ref().map(|p| p.dir.as_str()),
        session: plan.session.as_deref(),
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

/// What the agent and every tool it starts are told: its own run, so a run it
/// starts names it as parent; the database and project, so they all record in
/// one place; and the job and packet it works for.
fn environment(store: &Store, run: i64, plan: &Plan) -> Result<Vec<(String, String)>, Error> {
    let mut set = vec![(halt::RUN_VARIABLE.to_owned(), run.to_string())];
    set.push((super::profile::VARIABLE.to_owned(), plan.config.clone()));
    for (name, value) in store.child_environment() {
        set.push((name.to_owned(), value));
    }
    if let Some(job) = &plan.job {
        set.push((plan::JOB_VARIABLE.to_owned(), job.clone()));
    }
    if let Some(packet) = &plan.packet {
        set.push((plan::PACKET_VARIABLE.to_owned(), packet.dir.clone()));
    }
    // Delegate through this build even when another version is installed.
    let (_, path) = this_binary()?;
    set.push(("PATH".to_owned(), path.to_string_lossy().into_owned()));
    Ok(set)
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
