//! Provides restart snapshots, to support bounded supervision so that a master
//! can leave and return without launching a second copy of any stage.

use std::collections::HashMap;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

use super::stage::{Evidence, Stage};
use super::{Folder, Handoff, LiveJob, Observation, Presence, refuse};
use crate::commands::packets::job_error;
use crate::commands::run::is_lead;
use crate::commands::stdout::print_line_to_stdout;
use crate::commands::{links, profile};
use crate::error::Error;
use crate::packets::job_dir;
use crate::store::{Assignment, Downtime, Master, OpenHalt, Store};

const POLL: Duration = Duration::from_millis(500);

#[derive(Serialize)]
struct Snapshot {
    master: i64,
    job_limit: i64,
    limit_approved_at: Option<String>,
    active_jobs: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    request: Option<String>,
    state: &'static str,
    reason: &'static str,
    halt: Option<OpenHalt>,
    jobs: Vec<Job>,
}

#[derive(Serialize)]
struct Job {
    job: String,
    label: Option<String>,
    config: String,
    dir: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    assignment: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pending_revisions: Vec<String>,
    status: String,
    recorded_status: String,
    lead: Option<i64>,
    lead_agent: Option<i64>,
    supervise: Option<String>,
    stage: Stage,
    next: Option<String>,
    active: Vec<i64>,
    busy: bool,
    queued: bool,
    unread: i64,
    pending: Vec<i64>,
    last_run: Option<i64>,
    interruption: Option<Value>,
    downtime: Option<Downtime>,
    packets: Vec<Value>,
    validated: Option<String>,
    delivery: Option<String>,
    #[serde(flatten)]
    handoff: Handoff,
    stop_reason: Option<String>,
}

impl Job {
    /// The saved stage still describes the work. While all slots are taken,
    /// expose a wait command instead of offering an inadmissible launch.
    fn queue(&mut self, master: i64) {
        if self.working() || (self.supervise.is_none() && !self.stage.needs_slot()) {
            return;
        }
        self.queued = true;
        self.supervise = None;
        self.next = Some(format!("super-code master wait {master}"));
    }

    fn working(&self) -> bool {
        self.busy || !self.active.is_empty()
    }

    fn read(
        store: &Store,
        root: &Path,
        job: &str,
        assignment: Option<&Assignment>,
    ) -> Result<Self, Error> {
        let record = store
            .job(job)?
            .ok_or_else(|| job_error(job, "no such job"))?;
        let dir = job_dir(root, job);
        if Path::new(&record.dir) != dir {
            return Err(job_error(job, "return to the checkout that owns this job"));
        }
        links::check_destination(root, &dir)?;
        let folder = Folder::inspect(&dir)?;
        let mut sessions = store.sessions(job)?;
        let mut observed =
            Observation::new(store.packets(job)?, store.clean_steps(job)?, &sessions);
        let caller = crate::halt::calling_run();
        let lead = sessions.iter().rev().find(|s| is_lead(s)).map(|s| s.run);
        let own = lead.is_some() && lead == caller;
        // A lead asking what to do next must not see itself as a worker
        // to wait on. Master snapshots always include every live agent.
        if own {
            sessions.retain(|s| Some(s.run) != caller);
        }
        let master = assignment.map(|a| a.master);
        let live = LiveJob::from_sessions(&sessions);
        let presence = Presence {
            master: master.filter(|_| !own),
            held: master.is_some() && store.master_stopped(job)?,
            live: live.as_ref(),
            folder,
        };
        let validated = store.validated_commit(job)?;
        let evidence = Evidence {
            presence,
            job: &record,
            packets: &observed.packets,
            sessions: &sessions,
            unapplied: observed.unapplied(),
            validated: validated.is_some(),
        };
        let stage = evidence.stage();
        let next = evidence.next(stage);
        let supervise = evidence.supervise(stage, lead);
        observed.project(&record, &sessions, presence);
        let mut history = observed.history;
        let packets = observed
            .packets
            .iter()
            .map(|p| {
                json!({
                    "packet":p.id,"label":p.label,"status":p.status,"run":p.run_id,"tree":p.tree,
                    "agent":p.run_id.map(|run| history.agent(run))
                })
            })
            .collect();
        let delivery = observed
            .steps
            .iter()
            .rev()
            .find(|s| matches!(s.step.as_str(), "delivery" | "apply"));
        let interruption = observed
            .interruption
            .map(|(run, reason)| json!({"run":run, "reason":reason}));
        Ok(Job {
            job: job.to_owned(),
            label: assignment.map(|a| a.label.clone()),
            config: match assignment {
                Some(a) => a.config.clone(),
                None => profile::selected(store, root, &dir, None)?,
            },
            dir: record.dir,
            assignment: None,
            pending_revisions: Vec::new(),
            status: observed.status,
            recorded_status: record.status,
            lead,
            lead_agent: lead.map(|run| history.agent(run)),
            supervise,
            stage,
            next,
            active: sessions
                .iter()
                .filter(|run| run.status == "running")
                .map(|run| run.run)
                .collect(),
            busy: folder == Folder::Busy,
            queued: false,
            unread: store.lead_unread(job)?,
            pending: sessions
                .iter()
                .filter(|run| run.unread > 0)
                .map(|run| run.run)
                .collect(),
            last_run: sessions.last().map(|run| run.run),
            interruption,
            downtime: observed
                .interruption
                .and_then(|(run, _)| history.pauses.remove(&run)),
            packets,
            validated,
            delivery: delivery.map(|s| s.status.clone()),
            handoff: observed.handoff,
            stop_reason: record.stop_reason,
        })
    }
}

/// Only occupied slots participate. A held folder or an exiting process
/// can reserve a slot even when no agent is building.
pub(in crate::commands) fn active_state<'a>(
    statuses: impl Iterator<Item = &'a str>,
) -> Option<&'static str> {
    statuses
        .map(|status| match status {
            "wrapping_up" => (0, "wrapping_up"),
            "busy" => (1, "busy"),
            "pausing" => (2, "pausing"),
            "stopping" => (3, "stopping"),
            "orphaned" => (4, "orphaned"),
            _ => (5, "running"),
        })
        .max()
        .map(|(_, state)| state)
}

fn snapshot(store: &Store, group: &Master, detailed: bool) -> Result<Snapshot, Error> {
    store.close_abandoned_runs()?;
    let mut jobs = Vec::new();
    for (id, assignment) in store.assignments(group.id)? {
        let mut job = Job::read(store, Path::new(&group.root), &id, Some(&assignment))?;
        if detailed {
            job.assignment = Some(assignment.request);
            if job.recorded_status == "written" {
                job.pending_revisions = super::revisions::instructions(Path::new(&job.dir))?;
            }
        }
        jobs.push(job);
    }
    let active_jobs = jobs.iter().filter(|job| job.working()).count();
    let halt = store.open_halt()?;
    if halt.is_some() {
        for job in &mut jobs {
            job.next = Some("super-code halt show".to_owned());
            job.supervise = None;
        }
    } else if !group.stopped
        && active_jobs >= usize::try_from(group.job_limit).unwrap_or(usize::MAX)
    {
        for job in &mut jobs {
            job.queue(group.id);
        }
    }
    let activity = active_state(
        jobs.iter()
            .filter(|job| job.working())
            .map(|job| job.status.as_str()),
    );
    let state = if group.stopped {
        if activity.is_some() {
            "stopping"
        } else {
            "stopped"
        }
    } else if halt.is_some() {
        "halted"
    } else if jobs.is_empty() {
        "planning"
    } else if jobs.iter().all(|job| job.stage == Stage::Finished) {
        "finished"
    } else {
        activity.unwrap_or("attention")
    };
    Ok(Snapshot {
        master: group.id,
        job_limit: group.job_limit,
        limit_approved_at: group.limit_approved_at.clone(),
        active_jobs,
        request: detailed.then(|| group.request.clone()),
        state,
        reason: "snapshot",
        halt,
        jobs,
    })
}

fn print(report: &Snapshot) -> Result<(), Error> {
    print_line_to_stdout(&json!(report).to_string())
}

pub(super) fn show(store: &Store, group: &Master, detailed: bool) -> Result<(), Error> {
    print(&snapshot(store, group, detailed)?)
}

pub(super) fn list(store: &Store) -> Result<(), Error> {
    let mut members = HashMap::<_, Vec<_>>::new();
    for member in store.master_members()? {
        members.entry(member.master).or_default().push(member.job);
    }
    for group in store.masters()? {
        let mut jobs = members.remove(&group.id).unwrap_or_default();
        // Match the numeric order of the job directories in a snapshot.
        jobs.sort_by(|a, b| (a.len(), a).cmp(&(b.len(), b)));
        let title = group.request.lines().next().unwrap_or_default();
        let line = json!({
            "master": group.id, "request": title, "stopped": group.stopped,
            "jobs": jobs, "root": group.root, "job_limit": group.job_limit
        });
        print_line_to_stdout(&line.to_string())?;
    }
    Ok(())
}

pub(super) fn resume(store: &Store, root: &Path, job: &str) -> Result<(), Error> {
    let master = store.master_for_job(job)?;
    let assignment = match master {
        Some(id) => store
            .assignments(id)?
            .into_iter()
            .find(|(id, _)| id == job)
            .map(|(_, work)| work),
        None => None,
    };
    let mut view = Job::read(store, root, job, assignment.as_ref())?;
    if let Some(id) = master {
        match store.require_job_slot(job) {
            Ok(()) => {}
            Err(Error::MasterLimit { .. }) => view.queue(id),
            Err(error) => return Err(error),
        }
    }
    let mut record = json!(view);
    record["master"] = json!(master);
    record["halt"] = json!(store.open_halt()?);
    if record["halt"].is_object() {
        record["next"] = json!("super-code halt show");
        record["supervise"] = Value::Null;
    }
    print_line_to_stdout(&record.to_string())
}

fn pause(started: Instant, timeout: Duration) {
    thread::sleep(POLL.min(timeout.saturating_sub(started.elapsed())));
}

pub(super) fn wait(
    store: &Store,
    group: &Master,
    focus: Option<&str>,
    timeout: Duration,
) -> Result<(), Error> {
    let started = Instant::now();
    loop {
        let current = super::load(store, Path::new(&group.root), group.id)?;
        let mut report = snapshot(store, &current, false)?;
        let jobs: Vec<_> = report
            .jobs
            .iter()
            .filter(|job| focus.is_none_or(|id| id == job.job))
            .collect();
        if let Some(id) = focus
            && jobs.is_empty()
        {
            return Err(refuse(format!(
                "job {id} does not belong to master {}",
                group.id
            )));
        }
        report.reason = if report.halt.is_some() {
            "halt"
        } else if current.stopped {
            report.state
        } else if jobs.iter().any(|j| j.unread > 0) {
            "mail"
        } else if jobs.is_empty() {
            "empty"
        } else if jobs.iter().all(|j| j.stage == Stage::Finished) {
            "finished"
        } else if jobs.iter().any(|j| {
            !j.queued && j.stage != Stage::Finished && (!j.working() || j.stage == Stage::Orphaned)
        }) {
            "attention"
        } else if started.elapsed() >= timeout {
            "timeout"
        } else {
            pause(started, timeout);
            continue;
        };
        return print(&report);
    }
}

pub(super) fn drain(store: &Store, group: &Master, timeout: Duration) -> Result<(), Error> {
    let started = Instant::now();
    loop {
        let current = super::load(store, Path::new(&group.root), group.id)?;
        let report = snapshot(store, &current, false)?;
        if !current.stopped {
            return Err(refuse("the master was resumed by another session"));
        }
        if !report.jobs.iter().any(Job::working) {
            return Ok(());
        }
        if started.elapsed() >= timeout {
            print(&report)?;
            return Err(refuse(format!(
                "master {} is still stopping. Check the active runs and busy jobs with `super-code master status {}`",
                group.id, group.id
            )));
        }
        pause(started, timeout);
    }
}
