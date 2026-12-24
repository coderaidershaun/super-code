//! Provides supervision of independent jobs, to support a master in any host
//! session so that one request can survive the loss of its original conversation.

mod dispatch;
mod observation;
mod presence;
pub(in crate::commands) mod revisions;
mod stage;
mod status;

pub(in crate::commands) use observation::{Handoff, Observation, Workflow};
pub(in crate::commands) use presence::{Folder, LiveJob, Presence, check_packets};
pub(in crate::commands) use status::active_state;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;

use crate::commands::run::{read_prompt, short_label};
use crate::commands::stdout::print_line_to_stdout;
use crate::commands::store_options::StoreOptions;
use crate::commands::{config::configs_of, profile, start};
use crate::error::Error;
use crate::halt;
use crate::packets::git;
use crate::store::{Assignment, Master, Store};

/// Supervise several jobs, each with its own code-lead, packet orchestrators and checks.
#[derive(clap::Args)]
#[command(after_help = "\
Use /super-master in an installed host, or start a master, add one job per independent
outcome and launch the code-leads. Each supervises its job through verification.
The interactive master handles approval and delivery decisions.
A master runs three jobs at a time by default. Re-run master launch when a slot opens.
Only raise this master's limit after the user approves a specific number of jobs.

Status, wait and resume print a JSON snapshot with each job's next action. None starts
a vendor. A stop holds all jobs until master resume --release-stop. Run master list to
find a lost number. Job and run numbers still work with sessions, message and show.")]
pub struct MasterOptions {
    #[command(subcommand)]
    action: Action,
    #[command(flatten)]
    store: StoreOptions,
}

#[derive(clap::Subcommand)]
enum Action {
    /// Save the original request and return a master number. Read stdin if omitted
    Start {
        request: Option<String>,
        #[arg(long, conflicts_with = "request")]
        prompt_file: Option<PathBuf>,
        /// Default profile for assignments
        #[arg(long)]
        config: Option<String>,
    },
    /// Reserve one job. Repeating the same label and assignment returns the original job
    Add {
        master: i64,
        #[arg(value_parser = short_label)]
        label: String,
        /// Exact assignment and constraints, or stdin
        request: Option<String>,
        #[arg(long, conflicts_with = "request")]
        prompt_file: Option<PathBuf>,
        /// This job's profile overrides the master's default
        #[arg(long)]
        config: Option<String>,
    },
    /// Set the number of concurrent jobs for this master. Does not launch or stop work
    Limit {
        master: i64,
        #[arg(value_parser = clap::value_parser!(i64).range(1..))]
        count: i64,
        /// Confirm the user explicitly approved this count. Required above three
        #[arg(long)]
        user_approved: bool,
    },
    /// Launch unstarted assignments in job order until the master reaches its limit
    Launch {
        master: i64,
        /// Resume just this job's code-lead in its original folder
        #[arg(long, value_name = "JOB")]
        retry: Option<String>,
        /// Use a new vendor session when the previous one expired
        #[arg(long, requires = "retry")]
        fresh: bool,
        /// Pass the person's revision to an unconfirmed lead. Use - to read from stdin
        #[arg(long, requires = "retry", value_name = "TEXT")]
        instruction: Option<String>,
    },
    /// List masters in this project, newest first
    List,
    /// Show current runs, mail counts, interruptions and next steps
    Status { master: i64 },
    /// Return on mail, a needed action, a stop, completion or the deadline
    Wait {
        master: i64,
        /// Focus on one job while others await a decision
        #[arg(long)]
        job: Option<String>,
        #[arg(long, default_value_t = 30, value_name = "SECONDS")]
        timeout: u64,
    },
    /// Pause all member jobs and wait for their agents to exit. Checkouts are kept
    Stop {
        master: i64,
        #[arg(long, default_value_t = 30, value_name = "SECONDS")]
        timeout: u64,
    },
    /// Recover the request and assignments without spending a turn
    Resume {
        master: i64,
        /// Explicitly release a drained stop, only when the person asked to continue
        #[arg(long)]
        release_stop: bool,
    },
}

/// Recover a job's files, agents, unread counts and next step without starting a vendor.
#[derive(clap::Args)]
pub struct ResumeOptions {
    pub(super) job: String,
    #[command(flatten)]
    pub(super) store: StoreOptions,
}

fn refuse(reason: impl Into<String>) -> Error {
    Error::CheckRefused {
        reason: reason.into(),
    }
}

fn interactive() -> Result<(), Error> {
    if std::env::var_os(halt::RUN_VARIABLE).is_some() {
        return Err(refuse(
            "only the interactive session supervises jobs. Use `super-code sessions` or `super-code message lead <TEXT>`",
        ));
    }
    Ok(())
}

fn root(cwd: &Path) -> Result<PathBuf, Error> {
    fs::canonicalize(cwd).map_err(|source| Error::Io {
        path: cwd.to_owned(),
        source,
    })
}

fn load(store: &Store, cwd: &Path, id: i64) -> Result<Master, Error> {
    let master = store
        .master(id)?
        .ok_or_else(|| refuse(format!("no such master {id}. Run `super-code master list`")))?;
    if Path::new(&master.root) != cwd {
        return Err(refuse(format!(
            "master {id} belongs to another checkout. Return to {}",
            master.root
        )));
    }
    Ok(master)
}

/// # Errors
/// Reports a missing job, a store failure or a recorded agent trying to take over.
pub fn resume(cwd: &Path, options: &ResumeOptions) -> Result<(), Error> {
    let store = options.store.open(cwd)?;
    store.close_abandoned_runs()?;
    if std::env::var_os(halt::RUN_VARIABLE).is_some() && !caller_leads(&store, &options.job)? {
        return Err(refuse(
            "only the interactive session or this job's code-lead can recover it",
        ));
    }
    status::resume(&store, &root(cwd)?, &options.job)
}

pub(in crate::commands) fn caller_leads(store: &Store, job: &str) -> Result<bool, Error> {
    let Some(caller) = halt::calling_run() else {
        return Ok(false);
    };
    Ok(store.sessions(job)?.iter().any(|run| {
        run.run == caller && run.status == "running" && crate::commands::run::is_lead(run)
    }))
}

/// Delivery and permanent stops require a human decision at the master.
pub(in crate::commands) fn can_supervise(status: &str) -> bool {
    matches!(
        status,
        "written" | "confirmed" | "running" | "ended" | "merged" | "verified" | "cleaning"
    )
}

/// # Errors
/// Refuses mixed projects, changes to assigned work, or launches during a stop or halt.
pub fn run(cwd: &Path, options: &MasterOptions) -> Result<(), Error> {
    interactive()?;
    let cwd = &root(cwd)?;
    let store = &options.store.open(cwd)?;
    match &options.action {
        Action::Start {
            request,
            prompt_file,
            config,
        } => {
            halt::refuse_if_open(store)?;
            let request = read_prompt(request.as_deref(), prompt_file.as_deref())?;
            let config = profile::inherited(cwd, config.as_deref())?;
            configs_of(cwd)?.resolve(&config, start::LEAD)?;
            git::ensure_repository(cwd).map_err(|error| refuse(error.to_string()))?;
            let id =
                store.create_master(request.trim_end(), &config, &cwd.display().to_string())?;
            let next = format!("super-code master add {id} <LABEL> <ASSIGNMENT>");
            print_line_to_stdout(&json!({"master":id, "config":config, "job_limit": Master::DEFAULT_JOB_LIMIT, "next":next}).to_string())
        }
        Action::Add {
            master,
            label,
            request,
            prompt_file,
            config,
        } => {
            let group = load(store, cwd, *master)?;
            if group.stopped {
                return Err(refuse(format!(
                    "master {master} has stopped. New assignments are on hold"
                )));
            }
            let assignment = Assignment {
                master: group.id,
                label: label.trim().to_owned(),
                request: read_prompt(request.as_deref(), prompt_file.as_deref())?
                    .trim_end()
                    .to_owned(),
                config: config.clone().unwrap_or_else(|| group.config.clone()),
            };
            dispatch::add(store, &group, &assignment)
        }
        Action::Limit {
            master,
            count,
            user_approved,
        } => {
            let group = load(store, cwd, *master)?;
            store.set_job_limit(&group, *count, *user_approved)?;
            status::show(store, &load(store, cwd, *master)?, false)
        }
        Action::Launch {
            master,
            retry,
            fresh,
            instruction,
        } => {
            let group = load(store, cwd, *master)?;
            halt::refuse_if_open(store)?;
            if group.stopped {
                return Err(refuse(format!(
                    "master {master} has stopped. Wait for the person to authorize `super-code master resume {master} --release-stop`"
                )));
            }
            let instruction = instruction
                .as_deref()
                .map(|text| read_prompt(Some(text), None))
                .transpose()?;
            let launched = dispatch::launch(
                store,
                &group,
                retry.as_deref(),
                *fresh,
                instruction.as_deref(),
            );
            // Even a partially successful launch must name the jobs that started.
            status::show(store, &load(store, cwd, *master)?, false)?;
            launched
        }
        Action::List => status::list(store),
        Action::Status { master } => status::show(store, &load(store, cwd, *master)?, false),
        Action::Wait {
            master,
            job,
            timeout,
        } => status::wait(
            store,
            &load(store, cwd, *master)?,
            job.as_deref(),
            Duration::from_secs(*timeout),
        ),
        Action::Stop { master, timeout } => {
            let group = load(store, cwd, *master)?;
            store.set_master_stop(&group, true)?;
            status::drain(store, &group, Duration::from_secs(*timeout))?;
            status::show(store, &load(store, cwd, *master)?, false)
        }
        Action::Resume {
            master,
            release_stop,
        } => {
            let mut group = load(store, cwd, *master)?;
            if group.stopped && *release_stop {
                halt::refuse_if_open(store)?;
                status::drain(store, &group, Duration::ZERO)?;
                store.set_master_stop(&group, false)?;
                group.stopped = false;
            }
            status::show(store, &group, true)
        }
    }
}

pub(in crate::commands) fn allow_job(store: &Store, job: &str) -> Result<(), Error> {
    if store.master_stopped(job)? {
        let master = store
            .master_for_job(job)?
            .ok_or_else(|| refuse("the job lost its master record"))?;
        return Err(refuse(format!(
            "master {master} has stopped. Wait for the person to authorize `super-code master resume {master} --release-stop`"
        )));
    }
    Ok(())
}
