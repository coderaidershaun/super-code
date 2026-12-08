//! Provides the shapes of what the store records and returns, to support two back
//! ends behind one store so that callers record and read alike whichever holds them.

use std::process::{Command, Stdio};

use serde::Serialize;
use serde_json::Value;

/// One run as the store holds it.
#[derive(Serialize, Debug)]
pub struct RunRecord {
    pub run: i64,
    pub purpose: String,
    pub label: Option<String>,
    pub status: String,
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
    /// The step of the workflow a decision belongs to.
    pub step: Option<String>,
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
    pub commit_hash: Option<String>,
    pub detail: String,
}

/// A step to record.
pub struct NewCleanStep<'a> {
    pub job: &'a str,
    pub step: &'a str,
    pub position: i64,
    pub status: &'a str,
    pub purpose: Option<&'a str>,
    pub runs: &'a [i64],
    pub commit_hash: Option<&'a str>,
    pub detail: &'a str,
}

/// One request of a person, from its job folder on.
#[derive(Serialize, Debug, Clone)]
pub struct JobRecord {
    pub id: String,
    pub dir: String,
    pub status: String,
    pub confirmed_hash: Option<String>,
    pub confirmed_at: Option<String>,
    pub said: Option<String>,
    pub base: Option<String>,
    pub merged_tree: Option<String>,
    pub stop_reason: Option<String>,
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
    pub step_up_told: bool,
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
    StepUpTold,
}

/// A column of `job` that a command sets on its own.
#[derive(Clone, Copy)]
pub enum JobField {
    Status,
    Base,
    MergedTree,
    StopReason,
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
    pub resumed_from: Option<i64>,
    /// The run whose agent started this one.
    pub parent: Option<i64>,
    /// The step of the workflow a decision belongs to.
    pub step: Option<&'a str>,
    /// The job and packet the run works for.
    pub job: Option<&'a str>,
    pub packet: Option<&'a str>,
}

/// A value a command sets on one field of a job or packet: text, a number
/// or a flag, which both back ends can bind.
pub trait FieldValue: rusqlite::ToSql + postgres::types::ToSql + Sync {}

impl<T: rusqlite::ToSql + postgres::types::ToSql + Sync> FieldValue for T {}

/// A count too large for a signed 64-bit integer is stored as the largest.
pub(super) fn stored_count(count: Option<u64>) -> Option<i64> {
    count.map(|count| i64::try_from(count).unwrap_or(i64::MAX))
}

/// True while process `pid` exists. `kill -0` sends no signal; it only asks.
pub(super) fn is_alive(pid: i64) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}
