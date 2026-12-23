//! Provides the shapes of what the store records and returns, to support two back
//! ends behind one store so that callers record and read alike whichever holds them.

use std::time::{Duration, Instant};

use crate::vendors::Interruption;
use serde::Serialize;
use serde_json::Value;

/// One run as the store holds it.
#[derive(Serialize, Debug)]
pub struct RunRecord {
    pub run: i64,
    pub purpose: String,
    pub label: Option<String>,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interruption: Option<Interruption>,
    pub vendor: String,
    pub model: String,
    pub effort: String,
    pub config: String,
    pub config_file: String,
    /// The overridden fields with the config's own values.
    pub overridden: Option<Value>,
    pub skills: Vec<String>,
    pub skills_version: Option<String>,
    pub inexact: Option<String>,
    pub model_reported: Option<String>,
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub native_session_ids: Vec<String>,
    pub resumed_from: Option<i64>,
    pub exit_code: Option<i32>,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub duration_ms: Option<i64>,
    /// The run's length when it is over, its age while it runs.
    pub elapsed_ms: i64,
    pub tokens_input: Option<i64>,
    pub tokens_output: Option<i64>,
    pub tokens_cache_read: Option<i64>,
    pub tokens_cache_write: Option<i64>,
    pub tokens_reasoning: Option<i64>,
    /// `turns` while the counts are summed from each model call as the run
    /// goes, `end` once they are the vendor's own total; `None` with no count.
    pub tokens_from: Option<String>,
    pub cost_usd: Option<f64>,
    pub cwd: String,
    pub command: Vec<String>,
    pub prompt: String,
    pub final_message: Option<String>,
    pub parent: Option<i64>,
    /// The `super-code run` process that records the run, on the machine it
    /// runs on: what a signal to stop the run is sent to.
    #[serde(skip)]
    pub recorder_pid: i64,
    pub job: Option<String>,
    pub packet: Option<String>,
    /// The skill files a tool call of the agent named, as `<skill>/<file>`.
    pub skills_read: Vec<String>,
    /// The step of the workflow a decision belongs to, or of an agent
    /// super-code starts itself, such as `mend`.
    pub step: Option<String>,
    /// Where the skills came from: `config`, `concern` or `caller`.
    pub skills_from: Option<String>,
    /// The part the caller gave the agent: critic, challenger, reader or candidate.
    pub role: Option<String>,
    /// The caller's reason for the run, in one line.
    pub why: Option<String>,
}

/// One line exactly as a vendor wrote it.
#[derive(Serialize, Debug)]
pub struct RawLine {
    pub seq: i64,
    pub at: String,
    pub stream: String,
    pub line: String,
}

/// A halt as the store holds it.
#[derive(Serialize, Debug, Clone)]
pub struct OpenHalt {
    pub id: i64,
    pub code: String,
    pub message: String,
    pub raised_by_run: Option<i64>,
    pub raised_at: String,
    pub cleared_at: Option<String>,
}

/// One step of a clean-up: the plan, a change kept or discarded, a concern's
/// outcome, the orchestrator's run, the push or the apply.
#[derive(Serialize, Debug, Clone)]
pub struct CleanStep {
    pub step: String,
    pub position: i64,
    pub status: String,
    /// The concern the step belongs to, when it has one.
    pub purpose: Option<String>,
    pub runs: Vec<i64>,
    pub detail: String,
    /// The lines a kept change added and removed.
    pub added: Option<i64>,
    pub removed: Option<i64>,
}

/// A step to record.
pub struct NewCleanStep<'a> {
    pub job: &'a str,
    pub step: &'a str,
    pub position: i64,
    pub status: &'a str,
    pub purpose: Option<&'a str>,
    pub runs: &'a [i64],
    pub detail: &'a str,
    pub added: Option<i64>,
    pub removed: Option<i64>,
}

/// One request of a person, from its job folder on.
#[derive(Serialize, Debug, Clone)]
pub struct JobRecord {
    pub id: String,
    pub dir: String,
    pub status: String,
    pub confirmed_hash: Option<String>,
    pub said: Option<String>,
    pub base: Option<String>,
    pub merged_tree: Option<String>,
    pub stop_reason: Option<String>,
    /// sha256 of the policy and of the orchestration table the job started under.
    pub policy_hash: Option<String>,
    pub table_hash: Option<String>,
    /// The delivery choice on the ready screen, before any worker starts.
    pub apply_mode: Option<String>,
    /// The interactive host's session and assignments, when recorded at start.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lead: Option<Value>,
}

/// One orchestrator's packet.
#[derive(Serialize, Debug, Clone)]
pub struct PacketRecord {
    pub job: String,
    pub id: String,
    pub label: String,
    pub dir: String,
    pub status: String,
    pub job_hash: Option<String>,
    pub fit: Option<Value>,
    pub decision: Option<Value>,
    pub validation_hash: Option<String>,
    pub run_id: Option<i64>,
    pub tree: Option<String>,
    pub branch: Option<String>,
}

/// A step-up super-code told an orchestrator, and the run that took it.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct StepUp {
    /// The round that was counted when it was told, and the must that failed;
    /// `None` for one an older store recorded only as told.
    pub round: Option<i64>,
    pub check_id: Option<String>,
    /// The rung of the policy's ladder super-code named; `None` for one told
    /// before rungs were recorded.
    pub rung: Option<i64>,
    pub told_at: String,
    /// The first agent of the packet started after it was told.
    pub taken_by: Option<i64>,
}

/// One result of one check.
#[derive(Serialize, Debug, Clone)]
pub struct CheckRecord {
    pub id: i64,
    pub check_id: String,
    pub result: String,
    pub evidence: String,
    pub source: String,
    pub phase: String,
    pub by_run: Option<i64>,
    /// The packet's newest agent that had ended when the check was recorded:
    /// the run whose work it judged.
    pub after_run: Option<i64>,
    pub tree_hash: Option<String>,
    /// The round of the loop this result counted in; 0 when it did not count.
    pub counted: i64,
    pub at: String,
}

/// A result to record.
pub struct NewCheck<'a> {
    pub job: &'a str,
    pub packet: &'a str,
    pub check_id: &'a str,
    pub result: &'a str,
    pub evidence: &'a str,
    pub source: &'a str,
    pub phase: &'a str,
    pub by_run: Option<i64>,
    pub after_run: Option<i64>,
    pub tree_hash: Option<&'a str>,
}

/// A column of `packet` that a command sets on its own.
#[derive(Clone, Copy)]
pub enum PacketField {
    Status,
    Decision,
    RunId,
    Tree,
    Branch,
}

/// A column of `job` that a command sets on its own.
#[derive(Clone, Copy)]
pub enum JobField {
    Status,
    Base,
    MergedTree,
    StopReason,
    PolicyHash,
    TableHash,
    ApplyMode,
}

impl PacketField {
    pub(super) fn column(self) -> &'static str {
        match self {
            PacketField::Status => "status",
            PacketField::Decision => "decision",
            PacketField::RunId => "run_id",
            PacketField::Tree => "tree",
            PacketField::Branch => "branch",
        }
    }
}

impl JobField {
    pub(super) fn column(self) -> &'static str {
        match self {
            JobField::Status => "status",
            JobField::Base => "base",
            JobField::MergedTree => "merged_tree",
            JobField::StopReason => "stop_reason",
            JobField::PolicyHash => "policy_hash",
            JobField::TableHash => "table_hash",
            JobField::ApplyMode => "apply_mode",
        }
    }
}

/// What is known about a run when it starts.
pub struct NewRun<'a> {
    pub purpose: &'a str,
    pub label: Option<&'a str>,
    pub config: &'a str,
    pub config_file: &'a str,
    /// The overridden fields with the config's values, as a JSON object.
    pub overridden: Option<Value>,
    pub skills: &'a [String],
    pub skills_version: Option<&'a str>,
    pub vendor: &'a str,
    pub model: &'a str,
    pub effort: &'a str,
    pub inexact: Option<&'a str>,
    pub prompt: &'a str,
    pub cwd: &'a str,
    pub command: &'a [String],
    /// A continuation claims the session before any vendor events arrive.
    pub session: Option<&'a str>,
    pub resumed_from: Option<i64>,
    /// The run whose agent started this one.
    pub parent: Option<i64>,
    /// The step of the workflow a decision belongs to.
    pub step: Option<&'a str>,
    /// Where the skills came from: `config`, `concern` or `caller`.
    pub skills_from: &'a str,
    pub role: Option<&'a str>,
    pub why: Option<&'a str>,
    /// The job and packet the run works for: the packet's id, as `o1`.
    pub job: Option<&'a str>,
    pub packet: Option<&'a str>,
}

/// A value a command sets on one field of a job or packet: text, a number
/// or a flag, which both back ends can bind.
pub trait FieldValue: rusqlite::ToSql + postgres::types::ToSql + Sync {}

impl<T: rusqlite::ToSql + postgres::types::ToSql + Sync> FieldValue for T {}

/// Now, in UTC, as the stores write times: `2026-12-09T10:04:05.123Z`.
#[must_use]
pub fn now_utc() -> String {
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let seconds = since.as_secs();
    let days = i64::try_from(seconds / 86_400).unwrap_or(0);
    let of_day = seconds % 86_400;
    // The civil date of a count of days since 1970-01-01 (Howard Hinnant's method).
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        of_day / 3_600,
        of_day % 3_600 / 60,
        of_day % 60,
        since.subsec_millis()
    )
}

/// Milliseconds since 1970 of a time as the stores write it; `None` for
/// another form.
#[must_use]
pub fn millis_of(time: &str) -> Option<i64> {
    let number = |range: std::ops::Range<usize>| time.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    let millis = number(20..23).unwrap_or(0);
    // The count of days since 1970-01-01 of a civil date (Howard Hinnant's method).
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    Some(((days * 24 + hour) * 60 + minute) * 60_000 + second * 1_000 + millis)
}

/// The time from the first start of `runs` to the last end, or to now for one
/// still at work: the time they took together, not the longest of them.
#[must_use]
pub fn wall_ms(runs: &[RunRecord]) -> i64 {
    let spans: Vec<(i64, i64)> = runs
        .iter()
        .filter_map(|run| {
            let start = millis_of(&run.started_at)?;
            Some((start, start + run.elapsed_ms))
        })
        .collect();
    let first = spans.iter().map(|(start, _)| *start).min();
    let last = spans.iter().map(|(_, end)| *end).max();
    match (first, last) {
        (Some(first), Some(last)) => last - first,
        _ => runs.iter().map(|run| run.elapsed_ms).max().unwrap_or(0),
    }
}

/// A count too large for a signed 64-bit integer is stored as the largest.
pub(super) fn stored_count(count: Option<u64>) -> Option<i64> {
    count.map(|count| i64::try_from(count).unwrap_or(i64::MAX))
}

/// Consult both processes before releasing a checkout. These PIDs are
/// only used for liveness checks, never for signalling an old vendor.
pub(super) struct Processes {
    pub(super) run: i64,
    pub(super) recorder: i64,
    pub(super) vendor: Option<i64>,
    pub(super) boot: Option<String>,
}

impl Processes {
    pub(super) fn abandoned(&self) -> bool {
        if let Some((host, saved)) = self.boot.as_deref().and_then(|s| s.rsplit_once(':'))
            && let Some((now, current)) = super::repo::boot().and_then(|s| s.rsplit_once(':'))
            && host == now
            && saved != current
        {
            return true;
        }
        !crate::process::alive(self.recorder)
            && !self.vendor.is_some_and(crate::process::vendor_alive)
    }
}

impl PacketRecord {
    /// Serialize writer admission with judging, settling and merging a packet.
    /// The caller must reload mutable state after acquiring the lock.
    pub(crate) fn try_lock(&self) -> Result<Option<std::fs::File>, crate::error::Error> {
        super::place::try_lock_folder(self.dir.as_ref())
    }

    /// Give simultaneous registrations time to finish. A validation command
    /// may try to launch a writer while its parent holds the same lock.
    fn lock(&self) -> Result<std::fs::File, crate::error::Error> {
        let started = Instant::now();
        loop {
            if let Some(file) = self.try_lock()? {
                return Ok(file);
            }
            if started.elapsed() >= Duration::from_secs(2) {
                return Err(crate::error::Error::CheckRefused {
                    reason: format!(
                        "packet {} is busy. Retry after the current operation ends",
                        self.id
                    ),
                });
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    pub(crate) fn changed(&self) -> crate::error::Error {
        crate::error::Error::CheckRefused {
            reason: format!(
                "packet {} of job {} changed during this operation. Check its status before retrying",
                self.id, self.job
            ),
        }
    }

    pub(crate) fn lock_current(
        &self,
        store: &super::Store,
    ) -> Result<std::fs::File, crate::error::Error> {
        let lock = self.lock()?;
        if store
            .packet_by_dir(&self.dir)?
            .is_some_and(|now| now.status == self.status && now.run_id == self.run_id)
        {
            return Ok(lock);
        }
        Err(self.changed())
    }
}

/// Two turns on one vendor session can overwrite each other's work.
pub(super) fn session_busy() -> crate::error::Error {
    crate::error::Error::CheckRefused {
        reason: "this session is active. Find its run in `super-code sessions <JOB>` and steer it with `super-code message <RUN> <text>`".to_owned(),
    }
}

/// The routing details of one run, without its prompt or transcript.
#[derive(Serialize, Debug)]
pub struct Session {
    pub run: i64,
    #[serde(skip)]
    pub(crate) recorder_pid: i64,
    pub parent: Option<i64>,
    pub resumed_from: Option<i64>,
    pub packet: Option<String>,
    pub purpose: String,
    pub label: Option<String>,
    pub status: String,
    pub vendor: String,
    pub model: String,
    pub effort: String,
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub native_session_ids: Vec<String>,
    pub cwd: String,
    pub step: Option<String>,
    pub role: Option<String>,
    pub interruption: Option<Interruption>,
    pub unread: i64,
}

/// A note addressed to a run or the job's interactive lead.
#[derive(Serialize, Debug)]
pub struct Message {
    pub id: i64,
    /// The interactive lead has no run number.
    pub sender: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<i64>,
    /// Advisory status follows a peer's entire conversation, including replies.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub peer: bool,
    pub body: String,
    pub sent_at: String,
    pub read_at: Option<String>,
}
