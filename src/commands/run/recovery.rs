//! Provides interruption tracking across owner turns, to support safe retries
//! so that a returning supervisor cannot accept an unfinished worker's edits.

use std::collections::{BTreeMap, HashSet};

use crate::commands::decision::step::REVIEW_VALIDATION;
use crate::error::Error;
use crate::store::Session;
use crate::vendors::Interruption;

pub(in crate::commands) struct Work<'a> {
    pub(in crate::commands) attempts: usize,
    paused: BTreeMap<i64, &'a Session>,
}

impl<'a> Work<'a> {
    pub(in crate::commands) fn interrupted_runs(&self) -> impl Iterator<Item = i64> + '_ {
        self.paused.keys().copied()
    }

    pub(in crate::commands) fn interruption(&self) -> Option<&'a Session> {
        self.paused.last_key_value().map(|(_, run)| *run)
    }

    pub(in crate::commands) fn require_resolved(&self) -> Result<(), Error> {
        // An interrupted review owns no edits. The owner can request a
        // fresh decision, but every interrupted writer still blocks acceptance.
        self.paused
            .values()
            .rev()
            .find(|run| run.step.as_deref() != Some(REVIEW_VALIDATION))
            .map_or(Ok(()), |run| Err(paused(run)))
    }

    /// Do not replace an interrupted writer with a new assignment. Other
    /// writers can continue in their own independent worktrees.
    pub(super) fn require_checkout(
        &self,
        cwd: &std::path::Path,
        resume: Option<i64>,
    ) -> Result<(), Error> {
        if resume.is_some_and(|id| self.paused.contains_key(&id)) {
            return Ok(());
        }
        for run in self.paused.values().rev() {
            // Once a master releases a hold, an existing worker in this
            // owner's attempt can continue. Earlier attempts and new writers
            // still wait for the owner. Registration checks the generation.
            if run.purpose == super::ORCHESTRATION
                && run.interruption == Some(Interruption::Stopped)
                && resume.is_some_and(|worker| worker > run.run)
            {
                continue;
            }
            if run.step.is_none() && super::roster::overlaps(cwd, std::path::Path::new(&run.cwd)) {
                return Err(paused(run));
            }
        }
        Ok(())
    }
}

fn paused(run: &Session) -> Error {
    let reason = run.interruption.map_or("interrupted", |why| why.as_str());
    let next = if run.step.is_none()
        && !matches!(
            run.purpose.as_str(),
            super::ORCHESTRATION | super::CLEAN_ORCHESTRATION
        ) {
        format!(
            "resume the unfinished work with `super-code run --resume {}`",
            run.run
        )
    } else {
        "resume the owning workflow after the interruption is resolved".to_owned()
    };
    Error::CheckRefused {
        reason: format!(
            "run {} paused ({reason}). Preserve the checkout and {next}",
            run.run
        ),
    }
}

pub(in crate::commands) fn packet_work<'a>(sessions: &'a [Session], packet: &str) -> Work<'a> {
    let belongs = |run: &Session| run.packet.as_deref() == Some(packet);
    work(
        sessions,
        |run| belongs(run) && run.purpose == super::ORCHESTRATION,
        belongs,
    )
}

/// Managed repairs and cleanups share the job but each has its own checkpoint.
/// Only the owner's linked turns and their descendants belong to this step.
pub(in crate::commands) fn step_work(sessions: &[Session], owner: i64) -> Work<'_> {
    let mut previous = Some(owner);
    let mut owners = HashSet::new();
    for run in sessions.iter().rev() {
        if previous == Some(run.run) {
            owners.insert(run.run);
            previous = run.resumed_from;
        }
    }
    work(sessions, |run| owners.contains(&run.run), |_| false)
}

fn work(
    sessions: &[Session],
    is_owner: impl Fn(&Session) -> bool,
    belongs: impl Fn(&Session) -> bool,
) -> Work<'_> {
    let mut members = HashSet::new();
    let mut paused = BTreeMap::<i64, &Session>::new();
    let mut owner = None;
    let mut attempts = 0;
    for run in sessions {
        if is_owner(run) {
            if let Some(prior) = owner {
                attempts += usize::from(paused.is_empty());
                // A new owner replaces its own decisions. A worker's edits
                // remain in the tree until that worker actually continues.
                paused.retain(|id, worker| *id != prior && worker.step.is_none());
            }
            owner = Some(run.run);
        } else if owner.is_none()
            || !(belongs(run)
                || run.parent.is_some_and(|id| members.contains(&id))
                || run.resumed_from.is_some_and(|id| members.contains(&id)))
        {
            continue;
        }
        members.insert(run.run);
        if let Some(previous) = run.resumed_from {
            paused.remove(&previous);
        }
        if run.step.as_deref() == Some(REVIEW_VALIDATION) {
            paused.retain(|_, prior| prior.step != run.step || prior.parent != run.parent);
        }
        if run.interruption.is_some() {
            paused.insert(run.run, run);
        }
    }
    Work {
        attempts: attempts + usize::from(owner.is_some() && paused.is_empty()),
        paused,
    }
}
