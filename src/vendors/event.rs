//! Provides the event shapes every vendor's stream is translated into, to support
//! one stream and one record for all vendors so that a caller parses a run the same way.

use serde::Serialize;
use serde_json::Value;

use super::Effort;

/// One line of the stream `super-code run` prints and stores.
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Started {
        run: i64,
        purpose: String,
        label: Option<String>,
        config: String,
        /// The file that held the purpose: the named config's or the default's.
        config_file: String,
        vendor: &'static str,
        model: String,
        effort: Effort,
        /// Each field the caller overrode, with the config's own value.
        #[serde(skip_serializing_if = "Option::is_none")]
        overridden: Option<Value>,
        skills: Vec<String>,
        skills_version: Option<String>,
        cwd: String,
        /// The vendor's command line, with the prompt left out.
        command: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        resumed_from: Option<i64>,
        /// Why the model or effort may not be applied exactly, when the caller
        /// chose to run anyway.
        #[serde(skip_serializing_if = "Option::is_none")]
        inexact: Option<String>,
        /// What was done to fit the prompt to the model: `how`, and the runs
        /// that checked and rewrote it.
        #[serde(skip_serializing_if = "Option::is_none")]
        prompt_fit: Option<Box<Value>>,
    },
    Session {
        session_id: String,
        /// The model the vendor says it runs, when it says so.
        model: Option<String>,
    },
    Text {
        text: String,
    },
    ToolCall {
        id: String,
        name: String,
        input: Value,
    },
    ToolResult {
        id: String,
        output: Option<String>,
        is_error: bool,
    },
    Error {
        message: String,
    },
    /// A line exactly as the vendor wrote it. Printed only on request.
    Raw {
        stream: Stream,
        line: String,
    },
    Result {
        run: i64,
        status: Status,
        exit_code: Option<i32>,
        session_id: Option<String>,
        model: Option<String>,
        final_message: Option<String>,
        usage: Usage,
        cost_usd: Option<f64>,
        duration_ms: u64,
    },
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Stream {
    Stdout,
    Stderr,
}

impl Stream {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Stream::Stdout => "stdout",
            Stream::Stderr => "stderr",
        }
    }
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Running,
    Completed,
    Failed,
    Killed,
}

impl Status {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Running => "running",
            Status::Completed => "completed",
            Status::Failed => "failed",
            Status::Killed => "killed",
        }
    }
}

/// Token counts in one meaning for every vendor: `input_tokens` leaves out
/// cached tokens, and `reasoning_tokens` are part of `output_tokens`.
#[derive(Serialize, Debug, Clone, Default, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
}

impl Usage {
    /// True when the vendor gave at least one count.
    #[must_use]
    pub fn has_any(&self) -> bool {
        [
            self.input_tokens,
            self.output_tokens,
            self.cache_read_tokens,
            self.cache_write_tokens,
            self.reasoning_tokens,
        ]
        .iter()
        .any(Option::is_some)
    }

    /// Each count of `self` plus the same count of `other`; a count neither
    /// gave stays unknown.
    #[must_use]
    pub fn plus(&self, other: &Usage) -> Usage {
        let add = |a: Option<u64>, b: Option<u64>| match (a, b) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(0).saturating_add(b.unwrap_or(0))),
        };
        Usage {
            input_tokens: add(self.input_tokens, other.input_tokens),
            output_tokens: add(self.output_tokens, other.output_tokens),
            cache_read_tokens: add(self.cache_read_tokens, other.cache_read_tokens),
            cache_write_tokens: add(self.cache_write_tokens, other.cache_write_tokens),
            reasoning_tokens: add(self.reasoning_tokens, other.reasoning_tokens),
        }
    }
}

/// What a run's stream has told so far about how the run ends.
#[derive(Debug, Default)]
pub struct Outcome {
    pub session_id: Option<String>,
    pub model: Option<String>,
    pub final_message: Option<String>,
    /// The vendor's own total for the run, from its report at the end.
    pub usage: Usage,
    /// The counts summed from the vendor's report of each model call so far,
    /// for a vendor that reports them as the run goes; `None` for one that
    /// does not. A view shows them while the run goes, marked as a tally.
    pub turns: Option<Usage>,
    pub cost_usd: Option<f64>,
    /// The vendor reported a failure in its stream, whatever its exit code.
    pub failed: bool,
}

/// Reads one vendor's stream line by line.
pub trait Normaliser {
    /// Translates one JSON line of the vendor into events, and notes in
    /// `outcome` what the line tells about the session, usage and result.
    fn read(&mut self, line: &Value, outcome: &mut Outcome) -> Vec<Event>;
}

/// The string at `key`, when there is one.
#[must_use]
pub fn string_at(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// The count at `key`, when there is one.
#[must_use]
pub fn count_at(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(Value::as_u64)
}

/// A tool's output as text: a string as it is, anything else as JSON.
#[must_use]
pub fn output_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}
