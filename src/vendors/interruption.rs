//! Provides the reason an agent ran out of capacity, to support recovery
//! so that a full context can start fresh while a quota can reset.

use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Interruption {
    Capacity,
    Context,
    TurnLimit,
}

impl Interruption {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Capacity => "capacity",
            Self::Context => "context",
            Self::TurnLimit => "turn_limit",
        }
    }

    pub(crate) fn from_stored(value: &str) -> Option<Self> {
        [Self::Capacity, Self::Context, Self::TurnLimit]
            .into_iter()
            .find(|kind| kind.as_str() == value)
    }

    /// Only inspect vendor error and termination fields. Tool output and
    /// ordinary replies often quote these exact diagnostics.
    pub(super) fn reason(value: &Value) -> Option<Self> {
        match value {
            Value::String(text) => Self::diagnostic(text),
            Value::Array(errors) => errors.iter().find_map(Self::reason),
            Value::Object(_) => [
                "code",
                "type",
                "status",
                "status_code",
                "reason",
                "error",
                "message",
            ]
            .into_iter()
            .find_map(|field| Self::reason(&value[field])),
            Value::Number(n) if n.as_u64() == Some(429) => Some(Self::Capacity),
            _ => None,
        }
    }

    pub(crate) fn diagnostic(message: &str) -> Option<Self> {
        let text = message.to_ascii_lowercase().replace(['_', '-'], " ");
        let mentions = |patterns: &[&str]| patterns.iter().any(|phrase| text.contains(phrase));
        if mentions(&[
            "context length exceeded",
            "context window",
            "context limit",
            "maximum context length",
            "prompt is too long",
            "prompt too long",
            "input too long",
            "context overflow",
        ]) {
            Some(Self::Context)
        } else if mentions(&[
            "max tokens",
            "max output tokens",
            "max turns",
            "turn limit",
            "max completion tokens",
            "max budget",
            "output token limit",
            "maximum number of turns",
            "maximum output tokens",
            "max iterations",
        ]) {
            Some(Self::TurnLimit)
        } else if text.trim() == "429"
            || mentions(&[
                "rate limit",
                "usage limit",
                "hit your limit",
                "hit the limit",
                "quota exceeded",
                "exceeded your quota",
                "exceeded your current quota",
                "insufficient quota",
                "quota exhausted",
                "resource exhausted",
                "too many requests",
                "http 429",
                "credit balance is too low",
                "out of credits",
                "token limit",
                "tokens exhausted",
                "out of tokens",
                "weekly limit",
                "daily limit",
                "session limit reached",
            ])
        {
            Some(Self::Capacity)
        } else {
            None
        }
    }
}
