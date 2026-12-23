//! Provides the complete family of a run, to support handoffs and limits
//! so that a busy project cannot push early workers out of view.

use std::collections::HashSet;
use std::path::Path;

use crate::error::Error;
use crate::store::{PacketRecord, Session, Store};

/// Sessions come from the store in run order. Children always have a higher
/// number than their parent, so one pass covers arbitrary nesting.
pub(in crate::commands) fn family(sessions: &[Session], root: i64) -> Vec<&Session> {
    let mut found = HashSet::new();
    sessions
        .iter()
        .filter(|run| {
            let member =
                run.run == root || run.parent.is_some_and(|parent| found.contains(&parent));
            if member {
                found.insert(run.run);
            }
            member
        })
        .collect()
}

/// Include a worker resumed by the lead as well as decisions delegated
/// inside the packet. Earlier owners cannot interrupt a later attempt.
pub(in crate::commands) fn attempt<'a>(
    sessions: &'a [Session],
    packet: &str,
    owner: i64,
) -> Vec<&'a Session> {
    let mut members = HashSet::new();
    sessions
        .iter()
        .skip_while(|run| run.run < owner)
        .take_while(|run| {
            run.run == owner
                || run.packet.as_deref() != Some(packet)
                || run.purpose != super::ORCHESTRATION
        })
        .filter(|run| {
            let member = run.packet.as_deref() == Some(packet)
                || run.parent.is_some_and(|id| members.contains(&id));
            if member {
                members.insert(run.run);
            }
            member
        })
        .collect()
}

pub(super) fn overlaps(left: &Path, right: &Path) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

/// A resumed worker can finish after the first call hit a limit. The
/// newest unresolved interruption is the one that needs attention.
pub(in crate::commands) fn interrupted<'a>(runs: &[&'a Session]) -> Option<&'a Session> {
    let mut finished = HashSet::new();
    for &run in runs.iter().rev() {
        if run.status == "completed" || finished.contains(&run.run) {
            if let Some(previous) = run.resumed_from {
                finished.insert(previous);
            }
        } else if run.interruption.is_some() {
            return Some(run);
        }
    }
    None
}

/// A managed code-lead supervises this job from its project root. It
/// never writes in a build or cleanup checkout.
pub(in crate::commands) fn is_lead(run: &Session) -> bool {
    run.step.as_deref() == Some(super::PLAN)
        && run.purpose == crate::commands::start::LEAD
        && run.parent.is_none()
        && run.packet.is_none()
}

/// The supervising caller must not wait for its own process to exit.
/// Observers and replacement leads still wait for every active run.
pub(in crate::commands) fn active_other(run: &Session) -> bool {
    run.status == "running" && !(is_lead(run) && Some(run.run) == crate::halt::calling_run())
}

pub(in crate::commands) fn require_idle(store: &Store, job: &str) -> Result<(), Error> {
    store.close_abandoned_runs()?;
    if let Some(live) = store.sessions(job)?.iter().find(|run| active_other(run)) {
        return Err(Error::Job {
            job: job.to_owned(),
            problem: format!("run {} is still working. Retry when it ends", live.run),
        });
    }
    Ok(())
}

/// Show details for the latest runs without repeating entire transcripts.
/// The directory always has the full set, even after many continuations.
pub(in crate::commands) fn handoff(store: &Store, packet: &PacketRecord) -> Result<String, Error> {
    let sessions = store.sessions(&packet.job)?;
    let mut text = format!(
        "\n\n## Resume packet {}\nRead `super-code sessions {}` for every agent, parent, session ID, checkout, status and unread count. \
         Review earlier reports with `super-code show <RUN>` and partial work with `super-code show <RUN> --events`. \
         Read pending notes with `super-code inbox --peek <RUN>`. Run `super-code check list`. \
         Preserve finished work, including separate writer trees. Inspect each and use `super-code tree merge <PATH>` for outstanding changes. \
         Resume only unfinished workers with `super-code run --resume <RUN> <PROMPT>`. Keep the recorded pattern if already chosen.\n\nRecent runs, newest first\n",
        packet.id, packet.job
    );
    for run in sessions
        .iter()
        .rev()
        .filter(|r| r.packet.as_deref() == Some(&packet.id))
        .take(20)
    {
        let line = serde_json::json!(run).to_string();
        if text.len() + line.len() > 8192 {
            break;
        }
        text.push_str(&line);
        text.push('\n');
    }
    Ok(text)
}

/// Require all writers to have exited, or just the ones touching the
/// checkouts about to be merged. The caller holds the packet lock.
pub(in crate::commands) fn writers_idle(
    store: &Store,
    packet: &PacketRecord,
    trees: &[&Path],
) -> Result<(), Error> {
    store.close_abandoned_runs()?;
    for run in store.sessions(&packet.job)? {
        if run.status == "running"
            && run.packet.as_deref() == Some(&packet.id)
            && Some(run.run) != packet.run_id
            && (trees.is_empty() || trees.iter().any(|tree| overlaps(tree, Path::new(&run.cwd))))
        {
            return Err(Error::CheckRefused {
                reason: format!(
                    "run {} is still writing in {}. Wait for it to finish before continuing",
                    run.run, run.cwd
                ),
            });
        }
    }
    Ok(())
}
