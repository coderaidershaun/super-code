//! Provides the history of an agent across vendor calls, to support recovery
//! so that sessions, downtime and watch agree on which work continued.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::Duration;

use serde::Serialize;

use super::{RunRecord, Session, millis_of, records::utc};
use crate::error::Error;
use crate::vendors::Interruption;

impl super::records::NewRun<'_> {
    // A writing helper needs exclusivity against every potential writer.
    // Ordinary runs can still share a checkout with each other. Registration
    // holds the store lock even when a vendor outlives its recorder.
    pub(super) fn check_writer(&self, run: i64, cwd: &str) -> Result<(), Error> {
        fn workspace(path: &Path) -> &Path {
            path.ancestors()
                .find(|p| p.join(".git").exists())
                .unwrap_or(path)
        }
        let target = workspace(Path::new(self.cwd));
        let active = workspace(Path::new(cwd));
        if target.starts_with(active) || active.starts_with(target) {
            return Err(Error::CheckRefused {
                reason: format!(
                    "helper workspace {cwd} is busy with run {run}. Use a separate checkout"
                ),
            });
        }
        Ok(())
    }
}

pub(super) fn ended_lead(parent: i64) -> Error {
    Error::CheckRefused {
        reason: format!("code-lead run {parent} ended before helper registration"),
    }
}

pub(super) fn already_continued(previous: i64, next: i64) -> Error {
    Error::CheckRefused {
        reason: format!(
            "run {previous} already continued as run {next}. Inspect the latest turn before resuming"
        ),
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct Downtime {
    pub(crate) agent: i64,
    pub(crate) run: i64,
    pub(crate) reason: Interruption,
    pub(crate) paused_at: Option<String>,
    pub(crate) estimated: bool,
    pub(crate) resumed_by: Option<i64>,
    pub(crate) resumed_at: Option<String>,
    pub(crate) downtime_ms: Option<i64>,
}

#[derive(Debug, Default)]
pub(crate) struct Recovery {
    agents: HashMap<i64, i64>,
    turns: HashMap<i64, Vec<i64>>,
    pub(crate) pauses: BTreeMap<i64, Downtime>,
}

struct Turn<'a> {
    run: i64,
    previous: Option<i64>,
    started: &'a str,
    ended: Option<&'a str>,
    duration_ms: Option<i64>,
    reason: Option<Interruption>,
}

impl Turn<'_> {
    // A dead recorder leaves no exit time. The sweep froze its elapsed time
    // when both processes had disappeared.
    fn paused_at(&self) -> Option<String> {
        if let Some(ended) = self.ended {
            return Some(ended.to_owned());
        }
        let detected = millis_of(self.started)?.checked_add(self.duration_ms?)?;
        Some(utc(Duration::from_millis(detected.try_into().ok()?)))
    }
}

impl super::Store {
    /// Reject stale prompts before a paid prompt check. Registration repeats
    /// the check transactionally in case another caller starts in the meantime.
    pub(crate) fn require_latest(&self, job: &str, run: i64) -> Result<(), Error> {
        let sessions = self.sessions(job)?;
        if sessions.iter().any(|turn| turn.resumed_from == Some(run)) {
            let current = Recovery::from_sessions(&sessions).current(run);
            if sessions
                .iter()
                .any(|turn| turn.run == current && turn.status == "running")
            {
                return Err(super::records::session_busy());
            }
            return Err(already_continued(run, current));
        }
        Ok(())
    }
}

impl Recovery {
    pub(crate) fn from_sessions(sessions: &[Session]) -> Self {
        Self::collect(sessions.iter().map(|s| Turn {
            run: s.run,
            previous: s.resumed_from,
            started: &s.started_at,
            ended: s.ended_at.as_deref(),
            duration_ms: s.duration_ms,
            reason: s.interruption.filter(|_| s.status != "running"),
        }))
    }

    pub(crate) fn from_runs(newest_first: &[RunRecord]) -> Self {
        Self::collect(newest_first.iter().rev().map(|r| Turn {
            run: r.run,
            previous: r.resumed_from,
            started: &r.started_at,
            ended: r.ended_at.as_deref(),
            duration_ms: r.duration_ms,
            reason: r.interruption.filter(|_| r.status != "running"),
        }))
    }

    fn collect<'a>(oldest_first: impl Iterator<Item = Turn<'a>>) -> Self {
        let mut history = Self::default();
        for turn in oldest_first {
            let run = turn.run;
            // Old stores can contain forks. Never hide a second branch of
            // work or close the same interval twice.
            let mut agent = run;
            if let Some(previous) = turn.previous
                && previous < run
                && let Some(&root) = history.agents.get(&previous)
                && history.current(root) == previous
            {
                agent = root;
                history
                    .turns
                    .entry(root)
                    .or_insert_with(|| vec![root])
                    .push(run);
                if let Some(pause) = history.pauses.get_mut(&previous) {
                    pause.resumed_by = Some(run);
                    pause.resumed_at = Some(turn.started.to_owned());
                    let start = pause.paused_at.as_deref().and_then(millis_of);
                    pause.downtime_ms = start
                        .zip(millis_of(turn.started))
                        .map(|(start, end)| end.saturating_sub(start).max(0));
                }
            }
            history.agents.insert(run, agent);
            if let Some(reason) = turn.reason {
                history.pauses.insert(
                    run,
                    Downtime {
                        agent,
                        run,
                        reason,
                        paused_at: turn.paused_at(),
                        estimated: turn.ended.is_none(),
                        resumed_by: None,
                        resumed_at: None,
                        downtime_ms: None,
                    },
                );
            }
        }
        history
    }

    pub(crate) fn agent(&self, run: i64) -> i64 {
        self.agents.get(&run).copied().unwrap_or(run)
    }

    pub(crate) fn turns(&self, run: i64) -> &[i64] {
        let Some(root) = self.agents.get(&run) else {
            return &[];
        };
        self.turns
            .get(root)
            .map_or_else(|| std::slice::from_ref(root), Vec::as_slice)
    }

    pub(crate) fn current(&self, run: i64) -> i64 {
        self.turns(run).last().copied().unwrap_or(run)
    }
}
