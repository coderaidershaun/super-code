//! Provides session discovery and cooperative messaging, to support leads on any CLI
//! so that they can steer agents without opening a second writer on a live session.

use std::io::Write;
use std::path::Path;

use serde_json::json;

use super::run::prompt::read_prompt;
use super::stdout::print_line_to_stdout;
use super::store_options::StoreOptions;
use crate::error::Error;
use crate::halt;
use crate::store::Store;

/// List every run of a job as JSON lines, including vendor session IDs and unread counts.
#[derive(clap::Args)]
pub struct SessionsOptions {
    /// Job number, inherited inside a job
    #[arg(env = "SUPER_CODE_JOB")]
    job: String,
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
    for session in store.sessions(&options.job)? {
        let cli = crate::vendors::VendorName::from_stored(&session.vendor)
            .map(|name| name.vendor().facts().binary);
        let mut line = json!(session);
        line["cli"] = json!(cli);
        print_line_to_stdout(&line.to_string())?;
    }
    Ok(())
}

/// An interactive lead has no recorder. A recorded agent may steer its own
/// descendants, including those launched by another vendor, in the same job.
fn check_recipient(store: &Store, recipient: i64) -> Result<(), Error> {
    let target = store.run(Some(recipient))?;
    let Some(caller) = halt::calling_run() else {
        return Ok(());
    };
    let sender = store.run(Some(caller))?;
    if target.job == sender.job && sender.status == "running" {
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
    check_recipient(&store, options.run)?;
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
        let next = if run.session_id.is_some() && Path::new(&run.cwd).exists() {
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
            check_recipient(&store, id)?;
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
