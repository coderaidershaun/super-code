//! Provides the jobs, runs and halts of the store and what each run hangs under, to
//! support one view of every agent so that a person sees who started whom.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::Path;

use super::super::profile::Lead;
use super::super::{chosen, orchestration};
use super::activity::{Activity, View};
use super::nav::Node;
use crate::error::Error;
use crate::packets::{VALIDATION_FILE, validation::Level};
use crate::store::watch::JobUsage;
use crate::store::{PacketRecord, RunRecord, Store};

/// Keep this much recent history as well as the entire live tree.
const NEWEST_RUNS: u32 = 2_000;

/// Token counts in the common meaning of the store: `input` leaves out cached
/// tokens, and `reasoning` is part of `output`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub reasoning: u64,
}

impl Tokens {
    /// Every token the vendor was sent or wrote: reasoning is in the output.
    pub fn total(&self) -> u64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(self.cache_read)
            .saturating_add(self.cache_write)
    }

    /// The share of the prompt that was read from the cache, `None` with no prompt.
    pub fn hit_percent(&self) -> Option<u64> {
        let prompt =
            u128::from(self.input) + u128::from(self.cache_read) + u128::from(self.cache_write);
        (prompt > 0)
            .then(|| u64::try_from(u128::from(self.cache_read) * 100 / prompt).unwrap_or(100))
    }

    pub fn plus(self, other: Tokens) -> Tokens {
        Tokens {
            input: self.input.saturating_add(other.input),
            output: self.output.saturating_add(other.output),
            cache_read: self.cache_read.saturating_add(other.cache_read),
            cache_write: self.cache_write.saturating_add(other.cache_write),
            reasoning: self.reasoning.saturating_add(other.reasoning),
        }
    }
}

/// A run's counts, `None` while the store holds none.
pub fn tokens_of(run: &RunRecord) -> Option<Tokens> {
    from_counts([
        run.tokens_input,
        run.tokens_output,
        run.tokens_cache_read,
        run.tokens_cache_write,
        run.tokens_reasoning,
    ])
}

pub(super) fn from_counts(counts: [Option<i64>; 5]) -> Option<Tokens> {
    if counts.iter().all(Option::is_none) {
        return None;
    }
    let count = |count: Option<i64>| {
        count
            .and_then(|count| u64::try_from(count).ok())
            .unwrap_or(0)
    };
    Some(Tokens {
        input: count(counts[0]),
        output: count(counts[1]),
        cache_read: count(counts[2]),
        cache_write: count(counts[3]),
        reasoning: count(counts[4]),
    })
}

/// True while a run's counts are a tally of its model calls so far, not the
/// vendor's own total: a view marks them `≈`.
pub fn is_tally(run: &RunRecord) -> bool {
    run.tokens_from.as_deref() == Some("turns")
}

/// The pattern a packet's orchestrator recorded, as the view words it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decided {
    /// `fan-out+critic`, short enough for a row.
    pub tag: String,
    /// `fan-out+critic: <the orchestrator's reason>`.
    pub reasons: String,
    /// `fan-out+critic by step 4: <the step's text>`.
    pub by_step: String,
    /// The additions, or `none`.
    pub adds: String,
    /// The orchestrator's reason, as it gave it.
    pub reason: String,
}

/// One orchestrator's packet of a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PacketData {
    pub validation_issue: Option<&'static str>,
    pub id: String,
    pub label: String,
    pub status: String,
    pub pattern: Option<String>,
    pub decided: Option<Decided>,
    /// The orchestrator's run, once the packet has started.
    pub run: Option<i64>,
    /// The musts that pass now, and how many there are, when the validation reads.
    pub musts: Option<(usize, usize)>,
    /// Each check as `M1 must pass`, by its latest record; `none yet` when it has none.
    pub checks: Vec<String>,
    pub round: i64,
    pub step_ups: Vec<crate::store::StepUp>,
}

/// One request of a person, as the job table and its folder hold it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobData {
    pub id: String,
    /// `None` for a job that runs name but the store has no row of.
    pub status: Option<String>,
    /// A bounded preview of the job request's first nonempty line.
    pub request: Option<String>,
    pub said: Option<String>,
    pub base: Option<String>,
    /// Why the request stopped, when it did.
    pub stop_reason: Option<String>,
    pub packets: Vec<PacketData>,
    /// The clean-up orchestrator's plan, and each concern's outcome as
    /// `prune done`, once recorded.
    pub plan: Option<String>,
    pub outcomes: Vec<String>,
    /// The policy the job started under.
    pub policy_hash: Option<String>,
}

/// Job-folder evidence supplements the job status during planning and delivery.
/// Old jobs may lack the lead's assignment record.
#[derive(Debug, Default)]
pub(super) struct Details {
    pub(super) phase: Option<String>,
    pub(super) handoff: crate::commands::master::Handoff,
    pub(super) next: Option<String>,
    pub(super) interruption: Option<(i64, crate::vendors::Interruption)>,
    pub(super) brief: bool,
    pub(super) planned: bool,
    pub(super) delivered: Option<String>,
    pub(super) lead: Option<Lead>,
}

/// Everything the view shows, read at one moment.
#[derive(Debug, Default)]
pub struct WatchData {
    /// Newest first.
    pub runs: Vec<RunRecord>,
    pub jobs: Vec<JobData>,
    /// Completed stages in the offline example. Real data never sets this.
    pub(super) demo: Option<usize>,
    pub(super) details: HashMap<String, Details>,
    /// Complete job totals when the tree holds only recent run details.
    pub(super) usage: HashMap<String, JobUsage>,
    pub(super) activity: Activity,
    /// Each open halt as `code: message`.
    pub halts: Vec<String>,
    /// The repository and the records the data was read from, so a view of
    /// the wrong ones shows it.
    pub store: String,
    /// Why the data could not be read again, while it cannot: the view keeps
    /// what it read last and says so.
    pub unreadable: Option<String>,
    index: HashMap<i64, usize>,
    jobs_by_id: HashMap<String, usize>,
    /// The nodes right below each node, and below home under `None`, in the
    /// order a screen lists them.
    pub(super) kids: HashMap<Option<Node>, Vec<Node>>,
}

impl WatchData {
    /// The data of `runs` (newest first) and `jobs`, ready to be asked about.
    pub fn new(
        runs: Vec<RunRecord>,
        jobs: Vec<JobData>,
        halts: Vec<String>,
        store: String,
    ) -> WatchData {
        let activity = Activity::from_runs(&runs);
        Self::from_records(runs, jobs, halts, store, activity, HashMap::new())
    }

    fn from_records(
        runs: Vec<RunRecord>,
        jobs: Vec<JobData>,
        halts: Vec<String>,
        store: String,
        activity: Activity,
        usage: HashMap<String, JobUsage>,
    ) -> WatchData {
        let index = runs
            .iter()
            .enumerate()
            .map(|(at, run)| (run.run, at))
            .collect();
        let jobs_by_id = jobs
            .iter()
            .enumerate()
            .map(|(at, job)| (job.id.clone(), at))
            .collect();
        let mut data = WatchData {
            runs,
            jobs,
            demo: None,
            details: HashMap::new(),
            activity,
            usage,
            halts,
            store,
            unreadable: None,
            index,
            jobs_by_id,
            kids: HashMap::new(),
        };
        // A job that only runs name, such as one whose folder was made by
        // hand, is still a job of the view.
        let mut named: Vec<String> = data.runs.iter().filter_map(|run| run.job.clone()).collect();
        named.sort();
        named.dedup();
        for id in named {
            if data.job(&id).is_none() {
                data.jobs_by_id.insert(id.clone(), data.jobs.len());
                data.jobs.push(JobData {
                    id,
                    status: None,
                    request: None,
                    said: None,
                    base: None,
                    stop_reason: None,
                    packets: Vec::new(),
                    plan: None,
                    outcomes: Vec::new(),
                    policy_hash: None,
                });
            }
        }
        data.kids = data.children_of_every_node();
        data
    }

    /// Reads the store: runs abandoned by a killed recorder are closed first.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn load(store: &Store) -> Result<WatchData, Error> {
        store.close_abandoned_runs()?;
        let runs = store.runs_in_brief(NEWEST_RUNS, true)?;
        let usage = if runs.len() >= NEWEST_RUNS as usize {
            store.job_usage(runs[0].run)?.into_iter().collect()
        } else {
            HashMap::new()
        };
        let mut activity = Activity::read(store, &runs)?;
        let mut jobs = Vec::new();
        let mut details = HashMap::new();
        for job in store.jobs()? {
            let observed = activity.observe(store, &job, View::Terminal)?;
            let next = activity.next(store, &job, &observed)?;
            let packets = observed
                .packets
                .into_iter()
                .map(|packet| packet_data(store, packet))
                .collect::<Result<Vec<_>, Error>>()?;
            let steps = observed.steps;
            let plan = steps
                .iter()
                .find(|step| step.step == "plan")
                .map(|step| step.detail.split_whitespace().collect::<Vec<_>>().join(" "));
            let outcomes = crate::commands::master::Observation::outcomes(&steps)
                .map(|(title, status)| format!("{title} {status}"))
                .collect();
            let folder = Path::new(&job.dir);
            // A damaged optional file from an old job must not hide live runs.
            let lead = Lead::read(&job).ok().flatten();
            let delivered = steps
                .iter()
                .find(|step| {
                    step.step == "delivery" || (step.step == "apply" && step.status == "applied")
                })
                .map(|step| step.status.clone());
            details.insert(
                job.id.clone(),
                Details {
                    phase: Some(job.status),
                    handoff: observed.handoff,
                    next,
                    interruption: observed.interruption,
                    brief: folder.join(crate::packets::BRIEF_FILE).is_file(),
                    planned: folder.join(crate::packets::ORCHESTRATORS_FILE).is_file(),
                    delivered,
                    lead,
                },
            );
            jobs.push(JobData {
                request: first_line_of(&Path::new(&job.dir).join("prompt.md")),
                id: job.id,
                status: Some(observed.status),
                said: job.said,
                base: job.base,
                stop_reason: job.stop_reason.as_deref().map(stop_text),
                packets,
                plan,
                outcomes,
                policy_hash: job.policy_hash,
            });
        }
        let halts = store
            .halts(false)?
            .iter()
            .map(|halt| format!("{}: {}", halt.code, halt.message))
            .collect();
        let source = format!("{} ({})", store.shown(), store.project().repo);
        let mut data = Self::from_records(runs, jobs, halts, source, activity, usage);
        data.details = details;
        // A job that `start` made and no packet has yet has only its folder.
        let folder = store.folder();
        for job in data.jobs.iter_mut().filter(|job| job.status.is_none()) {
            job.request = first_line_of(&folder.join("jobs").join(&job.id).join("prompt.md"));
        }
        Ok(data)
    }

    pub fn run(&self, id: i64) -> Option<&RunRecord> {
        self.index.get(&id).map(|at| &self.runs[*at])
    }

    pub(super) fn lead(&self, id: &str) -> Option<&Lead> {
        self.details.get(id)?.lead.as_ref()
    }

    /// The lead's assignments as they were when the job started.
    pub fn lead_skills(&self, id: &str) -> Option<&[String]> {
        self.lead(id).map(|lead| lead.skills.as_slice())
    }

    pub fn job(&self, id: &str) -> Option<&JobData> {
        self.jobs_by_id.get(id).map(|at| &self.jobs[*at])
    }

    /// The packet whose orchestrator is the run `id`.
    pub fn packet_of_run(&self, id: i64) -> Option<&PacketData> {
        self.jobs
            .iter()
            .flat_map(|job| &job.packets)
            .find(|packet| packet.run == Some(self.activity.recovery.current(id)))
    }

    pub fn running_count(&self) -> usize {
        self.agents(None)
            .filter(|run| self.run_state(run) == "running")
            .count()
    }
}

/// `the reason (o1/m2)` from the JSON a stopped job keeps.
fn stop_text(stop: &str) -> String {
    let stop: serde_json::Value = serde_json::from_str(stop).unwrap_or_default();
    let reason = stop["reason"].as_str().unwrap_or("-").to_owned();
    match (stop["packet"].as_str(), stop["check"].as_str()) {
        (Some(packet), Some(check)) => format!("{reason} ({packet}/{check})"),
        _ => reason,
    }
}

fn first_line_of(file: &Path) -> Option<String> {
    // A one-line prompt can be as large as the whole request.
    const LIMIT: usize = 4_096;
    let mut preview = Vec::new();
    fs::File::open(file)
        .ok()?
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut preview)
        .ok()?;
    let truncated = preview.len() > LIMIT;
    preview.truncate(LIMIT);
    let mut text = String::from_utf8_lossy(&preview);
    if truncated && !text.ends_with('\n') {
        text.to_mut().push('…');
    }
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

/// Both watch modes use the latest result per check and the highest
/// counted round. Missing validation differs from a list with no checks.
#[derive(Debug, Default)]
pub(super) struct CheckSummary {
    pub unavailable: Option<&'static str>,
    pub musts: Option<(usize, usize)>,
    pub negotiables: Option<(usize, usize)>,
    pub checks: Vec<String>,
    pub round: i64,
}

impl CheckSummary {
    pub(super) fn load(store: &Store, packet: &PacketRecord) -> Result<Self, Error> {
        let records = store.checks(&packet.job, &packet.id)?;
        let mut summary = Self::default();
        let mut latest = HashMap::new();
        for record in &records {
            summary.round = summary.round.max(record.counted);
            latest.insert(record.check_id.as_str(), record.result.as_str());
        }
        let path = Path::new(&packet.dir).join(VALIDATION_FILE);
        let validation = match super::validation::read(&path, packet.validation_hash.as_deref()) {
            Ok(validation) => validation,
            Err(reason) => {
                summary.unavailable = Some(reason);
                return Ok(summary);
            }
        };
        let mut required = 0;
        let mut optional = 0;
        for (level, check) in validation.checks() {
            let result = latest.get(check.id.as_str()).copied().unwrap_or("none yet");
            if result == "pass" {
                match level {
                    Level::Must => required += 1,
                    Level::Negotiable => optional += 1,
                }
            }
            summary
                .checks
                .push(format!("{} {} {result}", check.id, level.as_str()));
        }
        summary.musts = Some((required, validation.must.len()));
        summary.negotiables = Some((optional, validation.negotiable.len()));
        Ok(summary)
    }
}

fn packet_data(store: &Store, packet: PacketRecord) -> Result<PacketData, Error> {
    let summary = CheckSummary::load(store, &packet)?;
    let pattern = packet
        .decision
        .as_ref()
        .and_then(|decision| decision["pattern"]["pattern"].as_str().map(str::to_owned));
    let decided = packet.decision.as_ref().and_then(|decision| {
        let adds = orchestration::adds_of(decision);
        Some(Decided {
            tag: orchestration::pattern_tag(decision)?,
            reasons: orchestration::pattern_reasons(decision)?,
            by_step: chosen::pattern_text(decision)?,
            adds: match adds.is_empty() {
                true => "none".to_owned(),
                false => adds.join(", "),
            },
            reason: decision["pattern"]["reason"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        })
    });
    Ok(PacketData {
        validation_issue: summary.unavailable,
        step_ups: store.step_ups(&packet.job, &packet.id)?,
        decided,
        run: packet.run_id,
        round: summary.round,
        id: packet.id,
        label: packet.label,
        status: packet.status,
        pattern,
        musts: summary.musts,
        checks: summary.checks,
    })
}
