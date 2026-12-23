//! Provides sender and recipient checks, to support cross-vendor messaging so that
//! inspecting another run never grants permission to answer for it.

use std::path::Path;

use crate::commands::run::{CLEAN_ORCHESTRATION, MEND, ORCHESTRATION, PLAN, RESOLVE};
use crate::error::Error;
use crate::halt;
use crate::store::{Mailbox, RunRecord, Store};

#[derive(Clone, Copy, Debug)]
pub(super) enum Address {
    Run(i64),
    Parent,
    Lead,
}

pub(super) fn refuse(text: &str) -> Error {
    Error::CheckRefused {
        reason: text.to_owned(),
    }
}

pub(super) fn caller_id() -> Result<Option<i64>, Error> {
    match halt::calling_run() {
        Some(id) if id > 0 => Ok(Some(id)),
        None if std::env::var_os(halt::RUN_VARIABLE).is_none() => Ok(None),
        _ => Err(refuse("SUPER_CODE_RUN must name a recorded run")),
    }
}

fn check_agent(run: &RunRecord) -> Result<(), Error> {
    // A surviving tool keeps the checkout reserved but cannot read mail
    // after its recorder dies. Preserve the old inbox for inspection.
    if !crate::process::alive(run.recorder_pid) {
        return Err(refuse(&format!(
            "run {} lost its recorder. Inspect `super-code watch --once` and contact its active successor",
            run.run
        )));
    }
    if matches!(
        run.purpose.as_str(),
        "system-1" | "prompt-improve" | "git-commit"
    ) {
        return Err(refuse(
            "a structured decision has no inbox. Message its parent instead",
        ));
    }
    Ok(())
}

pub(super) fn caller(store: &Store) -> Result<Option<RunRecord>, Error> {
    let Some(id) = caller_id()? else {
        return Ok(None);
    };
    let run = store.run(Some(id))?;
    if run.status != "running" {
        return Err(refuse(&format!(
            "run {id} ended. Only active agents can use their inbox"
        )));
    }
    check_agent(&run)?;
    Ok(Some(run))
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

/// Interactive leads can inspect all project runs. An agent may inspect descendants
/// and inherited inboxes, but a preview never grants permission to reply.
fn check_recipient(
    store: &Store,
    sender: Option<&RunRecord>,
    target: &RunRecord,
    peek: bool,
) -> Result<(), Error> {
    let Some(sender) = sender else {
        return Ok(());
    };
    if target.job == sender.job {
        if peek && inherited_inbox(store, sender, target)? {
            return Ok(());
        }
        let mut parent = target.parent;
        let mut child = target.run;
        while let Some(id) = parent.filter(|id| *id < child) {
            if id == sender.run {
                return Ok(());
            }
            let ancestor = store.run(Some(id))?;
            if ancestor.job != sender.job {
                break;
            }
            child = id;
            parent = ancestor.parent;
        }
    }
    Err(refuse(
        "an agent can only address descendants of its own run",
    ))
}

fn lead_inbox<'a>(store: &Store, job: &'a str) -> Result<Mailbox<'a>, Error> {
    if store.job(job)?.is_none() {
        return Err(refuse(&format!("job {job} has no recorded lead inbox")));
    }
    Ok(Mailbox::Lead(job))
}

pub(super) fn inbox_address<'a>(
    store: &Store,
    sender: Option<&RunRecord>,
    lead: Option<&'a str>,
    peek: Option<i64>,
) -> Result<Mailbox<'a>, Error> {
    if let Some(id) = peek {
        check_recipient(store, sender, &store.run(Some(id))?, true)?;
        return Ok(Mailbox::Run(id));
    }
    match (sender, lead) {
        (Some(run), None) => Ok(Mailbox::Run(run.run)),
        (None, Some(job)) => lead_inbox(store, job),
        (Some(_), Some(_)) => Err(refuse("only the interactive lead or master can use --lead")),
        (None, None) => Err(refuse(
            "no agent inbox selected. Use --peek <RUN> to inspect one or --lead <JOB> for lead mail",
        )),
    }
}

fn check_live(store: &Store, run: &RunRecord) -> Result<(), Error> {
    if run.status == "running" {
        return check_agent(run);
    }
    let next = if let Some(job) = &run.job
        && run.packet.is_some()
    {
        format!("review the packet with `super-code packets wait {job}`")
    } else if let Some(job) = &run.job
        && run.step.as_deref() == Some(PLAN)
        && let Some(master) = store.master_for_job(job)?
    {
        format!("inspect job {job} with `super-code master status {master}`")
    } else if let Some(job) = &run.job
        && run.step.as_deref() == Some(MEND)
    {
        format!("continue with `super-code packets verify {job}`")
    } else if let Some(job) = &run.job
        && (run.purpose == CLEAN_ORCHESTRATION
            || run.step.as_deref() == Some(RESOLVE)
            || (run.parent.is_some()
                && crate::commands::run::clean_up_above(&store.sessions(job)?, run.run).is_some()))
    {
        format!("continue with `super-code clean {job}`")
    } else if run.session_id.is_some() && Path::new(&run.cwd).exists() {
        format!("use `super-code run --resume {}` for a new turn", run.run)
    } else {
        "start a fresh run with the revised instructions".to_owned()
    };
    Err(refuse(&format!("run {} ended, {next}", run.run)))
}

/// The master can introduce two code-leads by run number. Neither lead gets
/// permission to inspect the other job's directory of sessions or read its mail.
fn peers(store: &Store, sender: &RunRecord, target: &RunRecord) -> Result<bool, Error> {
    let (Some(from), Some(to)) = (&sender.job, &target.job) else {
        return Ok(false);
    };
    if from == to {
        return Ok(sender.run != target.run);
    }
    let managed_lead = |run: &RunRecord| {
        run.purpose == crate::commands::start::LEAD && run.step.as_deref() == Some(PLAN)
    };
    if !managed_lead(sender) || !managed_lead(target) {
        return Ok(false);
    }
    let Some(master) = store.master_for_job(from)? else {
        return Ok(false);
    };
    Ok(store.master_for_job(to)? == Some(master))
}

/// Resolve relative addresses from the recorded sender. The job hint in the
/// environment may be stale after switching worktrees.
pub(super) fn destination<'a>(
    store: &Store,
    sender: Option<&'a RunRecord>,
    to: Address,
    peer: bool,
    in_reply_to: Option<i64>,
) -> Result<Mailbox<'a>, Error> {
    if peer && !matches!(to, Address::Run(_)) {
        return Err(refuse(
            "only a recorded agent can use --peer with a run number",
        ));
    }
    let id = match to {
        Address::Lead => {
            let job = sender
                .and_then(|run| run.job.as_deref())
                .ok_or_else(|| refuse("only a recorded agent in a job can message its lead"))?;
            return lead_inbox(store, job);
        }
        Address::Parent => sender
            .and_then(|run| run.parent.filter(|id| *id < run.run))
            .ok_or_else(|| {
                refuse("no recorded parent. Use `super-code message lead <TEXT>` in a job")
            })?,
        Address::Run(id) => id,
    };
    let target = store.run(Some(id))?;
    if peer {
        let agent = sender.ok_or_else(|| refuse("only a recorded agent can use --peer"))?;
        if !peers(store, agent, &target)? {
            return Err(refuse(
                "--peer requires another agent in your own job or two code-leads under the same master",
            ));
        }
    } else if in_reply_to.is_none() && matches!(to, Address::Run(_)) {
        check_recipient(store, sender, &target, false)?;
    } else if sender.is_some_and(|s| s.job != target.job) {
        return Err(refuse("an agent can only message runs in its own job"));
    }
    if target.status != "running" && sender.is_some_and(|s| s.job.is_some()) {
        return Err(refuse(&format!(
            "run {id} ended. Report to `super-code message lead <TEXT>`"
        )));
    }
    check_live(store, &target)?;
    Ok(Mailbox::Run(id))
}
