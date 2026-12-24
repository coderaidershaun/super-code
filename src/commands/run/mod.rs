//! Provides a single command for headless agent runs, to support multiple providers so that the
//! orchestrator can delegate and resume work consistently.

mod checkpoint;
mod child;
mod detached;
mod execute;
mod limits;
mod plan;
mod prompt;
mod pump;
mod recorder;
mod recovery;
mod roster;
mod skill_reads;

use std::path::{Path, PathBuf};

use super::fit::FitMode;
use super::store_options::StoreOptions;
use crate::config::is_purpose_name;
use crate::error::Error;
use crate::skills;
use crate::vendors::event::Status;
use crate::vendors::{Effort, VendorName};
pub(in crate::commands) use checkpoint::{
    Checkpoint, LEAD_LAUNCH, read_record, save_bytes, save_record,
};
pub(in crate::commands) use child::this_binary;
#[doc(hidden)]
pub use child::vendor_entry;
pub(in crate::commands) use detached::{Detached, generation, guard_launch};
pub(in crate::commands) use execute::{Execution, execute};
pub(in crate::commands) use limits::clean_up_above;
pub(in crate::commands) use plan::{
    JOB_VARIABLE, MEND, PLAN, Plan, RESOLVE, inherited_packet, is_helper_step,
};
pub(in crate::commands) use prompt::read_prompt;
pub(in crate::commands) use pump::Finished;
pub(in crate::commands) use recorder::Output;
pub(in crate::commands) use recovery::{packet_work, step_work};
pub(in crate::commands) use roster::{
    active_other, attempt, family, handoff, is_lead, require_idle, writers_idle,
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

    /// Ask a helper directly with --tier. Helpers are read-only by instruction unless started with --write. Resume with --resume RUN alone.
    #[arg(long, requires = "tier", conflicts_with_all = ["purpose", "resume", "step", "packet_owner", "checkpoint_after"])]
    helper: bool,

    /// Allow a standalone helper to edit. Requires --cwd DIR in a separate workspace outside the project and managed worktrees. Conflicts with --role reader.
    #[arg(long, requires_all = ["helper", "cwd"], conflicts_with = "resume")]
    write: bool,

    /// The skills to give the agent, comma-separated, in place of the purpose's
    #[arg(
        long,
        value_delimiter = ',',
        value_name = "SKILL,..",
        conflicts_with = "resume"
    )]
    skills: Option<Vec<String>>,

    /// Inspect cleanup concerns with their configured skills. Final review runs separately.
    #[arg(long, value_delimiter = ',', value_name = "TITLE,..", requires = "tier",
          conflicts_with_all = ["skills", "helper", "step", "packet_owner", "checkpoint_after", "resume"])]
    concern: Option<Vec<String>>,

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
    /// model, effort and directory. Omit the prompt after an interruption to resume the same task.
    #[arg(long, value_name = "RUN", conflicts_with = "purpose")]
    resume: Option<i64>,

    /// Continue the assignment in a fresh session (automatic for full context or an expired or missing session after interruption)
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
    /// [default: append for a new session]. New agent-to-agent prompts always use improve.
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

/// Helper tools may inspect the project and communicate without controlling workflows.
#[doc(hidden)]
pub const HELPER_VARIABLE: &str = "SUPER_CODE_HELPER";

/// A review is one isolated decision. Only its own pause belongs to the reviewer.
#[doc(hidden)]
pub const REVIEW_VARIABLE: &str = "SUPER_CODE_VALIDATION_REVIEW";

/// Private exit code for a managed turn that lost its slot before registration.
#[doc(hidden)]
pub const DEFERRED_EXIT: u8 = 75;

impl RunOptions {
    #[doc(hidden)]
    pub fn is_checkpoint(&self) -> bool {
        self.checkpoint_after.is_some()
    }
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
    let store = options.store.open(cwd)?;
    let cwd = super::profile::project(cwd, &store);
    // Refuse halted work before spending a model call on its prompt.
    crate::halt::refuse_if_open(&store)?;
    if let Some(parent) = crate::halt::calling_run() {
        store.require_unpaused(parent)?;
    }
    let mut plan = plan::plan(cwd, &options, &store)?;
    let inspection = options
        .concern
        .as_deref()
        .map(|titles| super::packets::clean::assign_inspection(&store, &mut plan, titles))
        .transpose()?;
    let _workspace = limits::helper_workspace(cwd, &plan)?;
    limits::refuse_too_many_skills(cwd, options.skills.as_deref())?;
    drop(limits::cleanup_writer(&store, &plan, options.resume)?);
    if let Some(given) = &options.skills {
        // The caller's mistake, not the project's: a refusal, not a halt.
        skills::check_names(given)?;
    }
    limits::refuse_if_packet_ended(&store, &plan, options.resume)?;
    let (mut prompt, prompt_fit) = prompt::prepare(cwd, &store, &plan, &options)?;
    if let Some(instructions) = inspection {
        prompt.insert_str(0, &instructions);
    }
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

/// The purpose of a build's orchestrators. Its runs, and the clean-up
/// orchestrator's, have their vendor's own sub-agent tool turned off, so that
/// every agent they start goes through `super-code run`.
pub(in crate::commands) const ORCHESTRATION: &str = "code-orchestration";
pub(in crate::commands) use super::packets::clean::CLEAN_ORCHESTRATION;
