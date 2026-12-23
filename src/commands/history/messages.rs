//! Provides session discovery and cooperative messaging, to support leads on any CLI
//! so that they can steer agents without opening a second writer on a live session.

use std::io::Write;
use std::path::Path;

use serde_json::json;

use crate::commands::run::{CLEAN_ORCHESTRATION, MEND, ORCHESTRATION, RESOLVE, read_prompt};
use crate::commands::stdout::print_line_to_stdout;
use crate::commands::store_options::StoreOptions;
use crate::error::Error;
use crate::halt;
use crate::store::{RunRecord, Store};

/// List every run of a job as JSON lines, including vendor session IDs and unread counts.
#[derive(clap::Args)]
pub struct SessionsOptions {
    /// Job number, inherited inside a job
    #[arg(env = "SUPER_CODE_JOB")]
    job: String,
    /// Include the interactive lead first, with a null run number
    #[arg(long)]
    include_lead: bool,
    #[command(flatten)]
    store: StoreOptions,
}

/// Queue a note for an active agent. The agent picks it up on its next inbox check.
#[derive(clap::Args)]
pub struct MessageOptions {
    /// The recipient's run number from `super-code sessions`
    run: i64,
    /// The message. Without one, read stdin
    text: Option<String>,
    #[command(flatten)]
    store: StoreOptions,
}

/// Print your pending messages as JSON lines, then mark those messages read.
#[derive(clap::Args)]
pub struct InboxOptions {
    /// Include previously read messages
    #[arg(long)]
    all: bool,
    /// Inspect a run's messages without acknowledging them
    #[arg(long, value_name = "RUN")]
    peek: Option<i64>,
    #[command(flatten)]
    store: StoreOptions,
}

fn refuse(text: &str) -> Error {
    Error::CheckRefused {
        reason: text.to_owned(),
    }
}

/// # Errors
/// Errors reading a job's sessions or printing them.
pub fn sessions(cwd: &Path, options: &SessionsOptions) -> Result<(), Error> {
    let store = options.store.open(cwd)?;
    store.close_abandoned_runs()?;
    if let Some(id) = halt::calling_run() {
        let caller = store.run(Some(id))?;
        if caller.job.as_deref() != Some(&options.job) {
            return Err(refuse("an agent can only list sessions for its own job"));
        }
    }
    if options.include_lead
        && let Some(job) = store.job(&options.job)?
        && let Some(lead) = crate::commands::profile::Lead::read(&job)?
    {
        let mut line = json!(lead);
        line["role"] = json!("lead");
        line["purpose"] = json!(crate::commands::start::LEAD);
        line["run"] = json!(null);
        line["status"] = json!("interactive");
        print_line_to_stdout(&line.to_string())?;
    }
    for session in store.sessions(&options.job)? {
        let cli = crate::vendors::VendorName::from_stored(&session.vendor)
            .map(|name| name.vendor().facts().binary);
        let mut line = json!(session);
        line["cli"] = json!(cli);
        print_line_to_stdout(&line.to_string())?;
    }
    Ok(())
}

/// A successor can inspect pending instructions left on earlier turns.
/// Only the current packet owner inherits the inboxes of the whole packet.
fn inherited_inbox(store: &Store, sender: &RunRecord, target: &RunRecord) -> Result<bool, Error> {
    if target.status == "running" || target.run >= sender.run {
        return Ok(false);
    }
    let mut previous = sender.resumed_from;
    let mut turn = sender.run;
    while let Some(id) = previous.filter(|id| *id < turn) {
        if id == target.run {
            return Ok(true);
        }
        turn = id;
        previous = store.run(Some(id))?.resumed_from;
    }
    if sender.purpose == CLEAN_ORCHESTRATION
        && let Some(job) = &sender.job
        && let Some(record) = store.job(job)?
    {
        let folder = Path::new(&record.dir).join("clean");
        let sessions = store.sessions(job)?;
        let pending =
            crate::commands::run::Checkpoint::cleanup(&folder, job, &sessions, Some(sender.run))?;
        return Ok(pending
            .workers(&sessions)
            .iter()
            .any(|worker| worker.run == target.run));
    }
    let (Some(job), Some(packet)) = (&sender.job, &sender.packet) else {
        return Ok(false);
    };
    Ok(sender.purpose == ORCHESTRATION
        && sender.packet == target.packet
        && store
            .packets(job)?
            .iter()
            .any(|p| &p.id == packet && p.run_id == Some(sender.run)))
}

/// A recorded agent may steer its own descendants in the same job.
/// An interactive lead has no recorder.
fn check_recipient(store: &Store, recipient: i64, peek: bool) -> Result<(), Error> {
    let target = store.run(Some(recipient))?;
    let Some(caller) = halt::calling_run() else {
        return Ok(());
    };
    let sender = store.run(Some(caller))?;
    if target.job == sender.job && sender.status == "running" {
        if peek && inherited_inbox(store, &sender, &target)? {
            return Ok(());
        }
        let mut parent = target.parent;
        let mut child = recipient;
        while let Some(id) = parent.filter(|id| *id < child) {
            if id == caller {
                return Ok(());
            }
            child = id;
            parent = store.run(Some(id))?.parent;
        }
    }
    Err(refuse(
        "an agent can only address descendants of its own run",
    ))
}

/// # Errors
/// Refuses an ended run or a caller outside the recipient's chain of parents.
pub fn send(cwd: &Path, options: &MessageOptions) -> Result<(), Error> {
    let store = options.store.open(cwd)?;
    let body = read_prompt(options.text.as_deref(), None)?;
    store.close_abandoned_runs()?;
    check_recipient(&store, options.run, false)?;
    let run = store.run(Some(options.run))?;
    if run.status == "running"
        && matches!(
            run.purpose.as_str(),
            "system-1" | "prompt-improve" | "git-commit"
        )
    {
        return Err(refuse(
            "a structured decision has no inbox. Message its parent instead",
        ));
    }
    let Some(id) = store.send_message(options.run, halt::calling_run(), &body)? else {
        let next = if let Some(job) = &run.job
            && run.packet.is_some()
        {
            format!("review the packet with `super-code packets wait {job}`")
        } else if let Some(job) = &run.job
            && run.step.as_deref() == Some(MEND)
        {
            format!("continue with `super-code packets verify {job}`")
        } else if let Some(job) = &run.job
            && (run.purpose == CLEAN_ORCHESTRATION
                || run.step.as_deref() == Some(RESOLVE)
                || (run.parent.is_some()
                    && crate::commands::run::clean_up_above(&store.sessions(job)?, run.run)
                        .is_some()))
        {
            format!("continue with `super-code clean {job}`")
        } else if run.session_id.is_some() && Path::new(&run.cwd).exists() {
            format!(
                "use `super-code run --resume {}` for a new turn",
                options.run
            )
        } else {
            "start a fresh run with the revised instructions".to_owned()
        };
        return Err(refuse(&format!("run {} ended, {next}", options.run)));
    };
    print_line_to_stdout(&json!({"message":id, "run":options.run, "status":"queued"}).to_string())
}

/// # Errors
/// Refuses an unaddressed inbox or a failed read. A broken pipe leaves the
/// unwritten message pending, including when a lead is checking for delivery.
pub fn inbox(cwd: &Path, options: &InboxOptions) -> Result<(), Error> {
    let store = options.store.open(cwd)?;
    let run = match options.peek {
        Some(id) => {
            check_recipient(&store, id, true)?;
            id
        }
        None => halt::calling_run().ok_or_else(|| {
            refuse("only an agent reads its own inbox. Use --peek <RUN> to inspect it")
        })?,
    };
    let mut out = std::io::stdout().lock();
    for message in store.messages(run, options.all)? {
        let line = json!(message);
        writeln!(out, "{line}")
            .and_then(|()| out.flush())
            .map_err(|source| Error::Stdout { source })?;
        if options.peek.is_none() && message.read_at.is_none() {
            store.acknowledge(run, message.id)?;
        }
    }
    Ok(())
}
