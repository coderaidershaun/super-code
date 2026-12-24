//! Provides the activity shared by both watch views, to support interrupted jobs
//! so that progress stays accurate even when no lead is waiting for the result.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use crate::commands::master::{Folder, LiveJob, Observation, Presence, check_packets};
use crate::commands::run::PLAN;
use crate::error::Error;
use crate::store::{JobRecord, MasterMember, Recovery, RunRecord, Store};

#[derive(Debug, Default)]
pub(super) struct Activity {
    pub(super) recovery: Recovery,
    pub(super) empty_masters: BTreeMap<i64, bool>,
    pub(super) job_limits: HashMap<i64, i64>,
    pub(super) members: HashMap<String, MasterMember>,
    pub(super) unread: HashMap<String, i64>,
    pub(super) missing_recorders: HashSet<i64>,
    live_jobs: HashMap<String, LiveJob>,
    live_runs: HashSet<i64>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum View {
    Terminal,
    Once,
}

impl Activity {
    pub(super) fn from_runs(runs: &[RunRecord]) -> Self {
        Self {
            recovery: Recovery::from_runs(runs),
            ..Self::default()
        }
    }

    pub(super) fn read(store: &Store, runs: &[RunRecord]) -> Result<Self, Error> {
        let mut activity = Self::from_runs(runs);
        for master in store.master_states()? {
            activity.empty_masters.insert(master.id, master.stopped);
            activity.job_limits.insert(master.id, master.job_limit);
        }
        for member in store.master_members()? {
            activity.empty_masters.remove(&member.master);
            activity.members.insert(member.job.clone(), member);
        }
        activity.unread = store.lead_unread_counts()?.into_iter().collect();
        for run in runs.iter().filter(|run| run.status == "running") {
            activity.live_runs.insert(run.run);
            let missing = !crate::process::alive(run.recorder_pid);
            if missing {
                activity.missing_recorders.insert(run.run);
            }
            if let Some(job) = &run.job {
                let live = activity.live_jobs.entry(job.clone()).or_default();
                if run.step.as_deref() == Some(PLAN) {
                    live.lead = Some(run.run);
                }
                live.packets |= run.packet.is_some();
                live.orphaned |= missing;
            }
        }
        Ok(activity)
    }

    pub(super) fn live(&self, job: &str) -> bool {
        self.live_jobs.contains_key(job)
    }

    pub(super) fn building(&self, job: &str) -> bool {
        self.live_jobs.get(job).is_some_and(|live| live.packets)
    }

    pub(super) fn lead(&self, job: &str) -> Option<i64> {
        self.live_jobs.get(job)?.lead
    }

    /// A resumed agent keeps its number. Commands still need the latest run.
    pub(super) fn turn_label(&self, run: i64) -> String {
        let agent = self.recovery.agent(run);
        if agent == run {
            format!("run {run}")
        } else {
            format!("agent {agent} · run {run}")
        }
    }

    pub(super) fn observe(
        &self,
        store: &Store,
        job: &JobRecord,
        view: View,
    ) -> Result<Observation, Error> {
        let phase = job.status.as_str();
        let live = self.live(&job.id);
        let active = self.live_jobs.get(&job.id).copied().unwrap_or_default();
        let member = self.members.get(&job.id);
        let planning = phase == "written" && member.is_some();
        let check_packets = check_packets(phase);
        // A stop closes the job before every packet writer has drained.
        let packets = if view == View::Terminal || check_packets || planning || active.packets {
            store.packets(&job.id)?
        } else {
            Vec::new()
        };
        // A local replay can finish cleanup without applying the result.
        let steps = if view == View::Terminal
            || (live && phase == "cleaning")
            || (phase == "finished" && job.apply_mode.as_deref() != Some("ask"))
        {
            store.clean_steps(&job.id)?
        } else {
            Vec::new()
        };
        let stale = check_packets
            && packets.iter().any(|p| match p.status.as_str() {
                "running" => p.run_id.is_none_or(|id| !self.live_runs.contains(&id)),
                "paused" | "failed" | "unfinished" => true,
                _ => false,
            });
        let held = member.is_some_and(|m| m.stopped);
        let inspect = !live && (member.is_some() || phase == "stopped");
        let presence = Presence {
            master: member.map(|m| m.master),
            held,
            live: self.live_jobs.get(&job.id).copied(),
            folder: if inspect {
                Folder::inspect(Path::new(&job.dir))?
            } else {
                Folder::Available
            },
        };
        let sessions = if stale || presence.check_turn(phase) || presence.check_lead(phase) {
            store.sessions(&job.id)?
        } else {
            Vec::new()
        };
        let mut view = Observation::new(packets, steps, &sessions);
        view.project(job, &sessions, presence);
        Ok(view)
    }
}
