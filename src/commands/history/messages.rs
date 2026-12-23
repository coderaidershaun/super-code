//! Provides session discovery and cooperative messaging, to support leads on any CLI
//! so that they can steer agents without opening a second writer on a live session.

use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::json;

use super::routing::{Address, caller, caller_id, destination, inbox_address, refuse};
use crate::commands::run::read_prompt;
use crate::commands::stdout::print_line_to_stdout;
use crate::commands::store_options::StoreOptions;
use crate::error::Error;
use crate::store::{MailFilter, Mailbox, NewMessage, RunRecord, Store};

/// List every run of a job as JSON lines, including vendor session IDs and unread counts.
#[derive(clap::Args)]
pub struct SessionsOptions {
    /// Job number, inherited inside a job
    #[arg(env = "SUPER_CODE_JOB")]
    job: String,
    /// Include the interactive lead or master first, with a null run number
    #[arg(long)]
    include_lead: bool,
    /// Show just the other active code-leads under this master
    #[arg(long, conflicts_with = "include_lead")]
    peers: bool,
    #[command(flatten)]
    store: StoreOptions,
}

fn address(text: &str) -> Result<Address, String> {
    match text {
        "parent" => Ok(Address::Parent),
        "lead" => Ok(Address::Lead),
        _ => text
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
            .map(Address::Run)
            .ok_or_else(|| "expected a run number, parent or lead".to_owned()),
    }
}

/// Queue a note for the recipient's next inbox check.
#[derive(clap::Args)]
pub struct MessageOptions {
    /// Active run number, parent or lead. Agents can steer only their descendants
    #[arg(value_parser = address, value_name = "RUN|parent|lead")]
    to: Address,
    /// Advise a live agent in your job. Managed code-leads can also advise each other under one master
    #[arg(long)]
    peer: bool,
    /// The message. Without one, read stdin
    text: Option<String>,
    #[command(flatten)]
    store: StoreOptions,
}

/// Reply to the sender of a message in your own inbox.
#[derive(clap::Args)]
pub struct ReplyOptions {
    /// The message ID from `super-code inbox`
    message: i64,
    /// Reply as the job's interactive lead or master
    #[arg(long, value_name = "JOB")]
    lead: Option<String>,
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
    /// Read the interactive lead's or master's inbox for this job
    #[arg(long, value_name = "JOB", conflicts_with = "peek")]
    lead: Option<String>,
    /// Wait up to this many seconds for matching mail. Prints nothing on timeout
    #[arg(long, value_name = "SECONDS", default_value_t = 0)]
    wait: u64,
    #[command(flatten)]
    store: StoreOptions,
}

/// # Errors
/// Errors reading a job's sessions or printing them.
pub fn sessions(cwd: &Path, options: &SessionsOptions) -> Result<(), Error> {
    let store = options.store.open(cwd)?;
    store.close_abandoned_runs()?;
    if let Some(id) = caller_id()? {
        let caller = store.run(Some(id))?;
        if caller.job.as_deref() != Some(&options.job) {
            return Err(refuse("an agent can only list sessions for its own job"));
        }
    }
    if options.peers {
        return peers(&store, &options.job);
    }
    if options.include_lead
        && let Some(job) = store.job(&options.job)?
    {
        let unread = store.lead_unread(&job.id)?;
        let line = if let Some(master) = store.master_for_job(&job.id)? {
            Some(json!({"role":"master", "master":master}))
        } else {
            let lead = crate::commands::profile::Lead::read(&job)?;
            (lead.is_some() || unread > 0).then(|| {
                let mut line = json!(lead);
                line["role"] = json!("lead");
                line["purpose"] = json!(crate::commands::start::LEAD);
                line
            })
        };
        if let Some(mut line) = line {
            line["run"] = json!(null);
            line["status"] = json!("interactive");
            line["unread"] = json!(unread);
            print_line_to_stdout(&line.to_string())?;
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

/// Expose contact details only. Another job's working directory, vendor
/// session ID, messages and workers stay out of the directory.
fn peers(store: &Store, job: &str) -> Result<(), Error> {
    if caller_id()?.is_some() && !crate::commands::master::caller_leads(store, job)? {
        return Err(refuse(
            "only the active code-lead or master can list other code-leads",
        ));
    }
    let master = store.master_for_job(job)?.ok_or_else(|| {
        refuse("this job has no master. Use `super-code sessions` to find agents in the job")
    })?;
    for member in store
        .master_members()?
        .into_iter()
        .filter(|m| m.master == master && m.job != job && !m.stopped)
    {
        for run in store.sessions(&member.job)?.into_iter().filter(|s| {
            crate::commands::run::is_lead(s)
                && s.status == "running"
                && crate::process::alive(s.recorder_pid)
        }) {
            let contact = json!({"master":master, "job":member.job, "label":member.label, "run":run.run, "vendor":run.vendor});
            print_line_to_stdout(&contact.to_string())?;
        }
    }
    Ok(())
}

fn deliver(
    store: &Store,
    sender: Option<&RunRecord>,
    to: Address,
    peer: bool,
    in_reply_to: Option<i64>,
    body: &str,
) -> Result<(), Error> {
    if body.contains('\0') {
        return Err(refuse("messages cannot contain a NUL byte"));
    }
    let recipient = destination(store, sender, to, peer, in_reply_to)?;
    let note = NewMessage {
        recipient,
        sender: sender.map(|run| run.run),
        in_reply_to,
        peer,
        body,
    };
    let id = store.queue_message(&note)?.ok_or_else(|| {
        refuse("a run ended before the message could be queued. Check `super-code sessions`")
    })?;
    let mut receipt = json!({"message":id, "run":null, "status":"queued"});
    match recipient {
        Mailbox::Run(run) => receipt["run"] = json!(run),
        Mailbox::Lead(job) => receipt["lead"] = json!(job),
    }
    if peer {
        receipt["peer"] = json!(true);
    }
    if let Some(original) = in_reply_to {
        receipt["in_reply_to"] = json!(original);
    }
    print_line_to_stdout(&receipt.to_string())
}

/// # Errors
/// Refuses an inactive run or an address the sender cannot reach.
pub fn send(cwd: &Path, options: &MessageOptions) -> Result<(), Error> {
    let store = options.store.open(cwd)?;
    let body = read_prompt(options.text.as_deref(), None)?;
    store.close_abandoned_runs()?;
    let sender = caller(&store)?;
    deliver(
        &store,
        sender.as_ref(),
        options.to,
        options.peer,
        None,
        &body,
    )
}

/// # Errors
/// Refuses a message outside the caller's inbox or a sender that has ended.
pub fn reply(cwd: &Path, options: &ReplyOptions) -> Result<(), Error> {
    let store = options.store.open(cwd)?;
    let body = read_prompt(options.text.as_deref(), None)?;
    store.close_abandoned_runs()?;
    let sender = caller(&store)?;
    let mailbox = inbox_address(&store, sender.as_ref(), options.lead.as_deref(), None)?;
    let original = store
        .mail(mailbox, MailFilter::Message(options.message))?
        .pop()
        .ok_or_else(|| refuse(&format!("message {} is not in your inbox", options.message)))?;
    let to = original.sender.map_or(Address::Lead, Address::Run);
    deliver(
        &store,
        sender.as_ref(),
        to,
        original.peer,
        Some(original.id),
        &body,
    )
}

/// # Errors
/// Refuses an unaddressed inbox or a failed read. A broken pipe leaves the
/// unwritten message pending, including when a lead is checking for delivery.
pub fn inbox(cwd: &Path, options: &InboxOptions) -> Result<(), Error> {
    let store = options.store.open(cwd)?;
    let sender = caller(&store)?;
    let mailbox = inbox_address(
        &store,
        sender.as_ref(),
        options.lead.as_deref(),
        options.peek,
    )?;

    // Release database locks between checks. No provider session needs a second writer.
    let filter = if options.all {
        MailFilter::All
    } else {
        MailFilter::Unread
    };
    let started = Instant::now();
    let timeout = Duration::from_secs(options.wait);
    let messages = loop {
        let messages = store.mail(mailbox, filter)?;
        let remaining = timeout.saturating_sub(started.elapsed());
        if !messages.is_empty() || remaining.is_zero() {
            break messages;
        }
        std::thread::sleep(remaining.min(Duration::from_millis(250)));
    };
    let mut out = std::io::stdout().lock();
    for message in messages {
        let line = json!(message);
        writeln!(out, "{line}")
            .and_then(|()| out.flush())
            .map_err(|source| Error::Stdout { source })?;
        if options.peek.is_none() && message.read_at.is_none() {
            store.mark_read(mailbox, message.id)?;
        }
    }
    Ok(())
}
