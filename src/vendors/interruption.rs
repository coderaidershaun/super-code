//! Provides recoverable reasons a turn ended, to support resumption so that
//! a full context can start fresh and an outage costs no retry.

use serde::de::value::{Error, StrDeserializer};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Interruption {
    Capacity,
    Context,
    TurnLimit,
    Network,
    Access,
    Unavailable,
    SessionExpired,
    ResumeFailed,
    Halted,
    /// The run store became unreachable while recording this turn.
    StoreLost,
    Abandoned,
    Timeout,
    Interrupted,
    Database,
    /// Only a recorded master pause can give a run this reason.
    Stopped,
}

impl Interruption {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Capacity => "capacity",
            Self::Context => "context",
            Self::TurnLimit => "turn_limit",
            Self::Network => "network",
            Self::Access => "access",
            Self::Unavailable => "unavailable",
            Self::SessionExpired => "session_expired",
            Self::ResumeFailed => "resume_failed",
            Self::Halted => "halted",
            Self::StoreLost => "store_lost",
            Self::Abandoned => "abandoned",
            Self::Timeout => "timeout",
            Self::Interrupted => "interrupted",
            Self::Database => "database",
            Self::Stopped => "stopped",
        }
    }

    pub(crate) fn from_stored(value: &str) -> Option<Self> {
        Self::deserialize(StrDeserializer::<Error>::new(value)).ok()
    }

    /// Only inspect vendor error and termination fields. Tool output and
    /// ordinary replies often quote these exact diagnostics.
    pub(super) fn reason(value: &Value) -> Option<Self> {
        match value {
            Value::String(text) => Self::diagnostic(text),
            Value::Array(errors) => errors.iter().find_map(Self::reason),
            Value::Object(_) => [
                "code",
                "error_code",
                "errorCode",
                "errorType",
                "type",
                "status",
                "status_code",
                "statusCode",
                "api_error_status",
                "reason",
                "error",
                "errors",
                "message",
            ]
            .into_iter()
            .find_map(|field| Self::reason(&value[field])),
            Value::Number(n) => Self::http(n.as_u64()?),
            _ => None,
        }
    }

    /// Before the event stream starts a CLI may print only an API error.
    /// Never treat a nested tool event or an assistant's text as a stop.
    pub(crate) fn error_envelope(value: &Value) -> Option<Self> {
        let fields = value.as_object()?;
        if fields
            .keys()
            .all(|key| matches!(key.as_str(), "error" | "request_id" | "code" | "status"))
        {
            Self::reason(fields.get("error")?).or_else(|| Self::reason(value))
        } else {
            None
        }
    }

    fn http(status: u64) -> Option<Self> {
        match status {
            401 | 403 => Some(Self::Access),
            402 | 429 => Some(Self::Capacity),
            408 => Some(Self::Network),
            500 | 502 | 503 | 504 | 529 => Some(Self::Unavailable),
            _ => None,
        }
    }

    /// A bare number can be an error code in a structured field. In text,
    /// demand a prefix so that line numbers and token counts do not qualify.
    fn http_in(text: &str) -> Option<Self> {
        if let Ok(status) = text.trim().parse::<u64>() {
            return Self::http(status);
        }
        let mut prefix = false;
        for word in text.split([' ', ':', '=']).filter(|word| !word.is_empty()) {
            if prefix
                && let Ok(status) = word.trim_end_matches(['.', ',']).parse::<u64>()
                && let Some(reason) = Self::http(status)
            {
                return Some(reason);
            }
            prefix = matches!(
                word,
                "http" | "http/1.1" | "http/2" | "status" | "code" | "error"
            );
        }
        None
    }

    pub(crate) fn diagnostic(message: &str) -> Option<Self> {
        let text = message.to_ascii_lowercase().replace(['_', '-'], " ");
        let mentions = |patterns: &[&str]| patterns.iter().any(|phrase| text.contains(phrase));
        if let Some(reason) = Self::http_in(&text) {
            Some(reason)
        } else if text.trim() == "invalid token"
            || mentions(&[
                "authentication failed",
                "authentication error",
                "authentication required",
                "unauthenticated",
                "unauthorized",
                "access denied",
                "permission denied",
                "permission error",
                "invalid api key",
                "incorrect api key",
                "invalid grant",
                "invalid authentication",
                "invalid access token",
                "invalid auth token",
                "invalid bearer token",
                "token expired",
                "token has expired",
                "refresh token",
                "credentials expired",
                "credentials have expired",
                "login session expired",
                "login session has expired",
                "auth session expired",
                "authentication session expired",
                "cloud credential error",
                "oauth org not allowed",
                "account on hold",
                "signin required",
                "not logged in",
                "not signed in",
                "log in again",
                "sign in again",
                "please run /login",
            ])
        {
            Some(Self::Access)
        } else if mentions(&[
            // Missing transcripts require a fresh handoff. A login failure
            // or a busy session must keep the original conversation.
            "session not found",
            "session expired",
            "session has expired",
            "session no longer exists",
            "no saved session found",
            "no session found with",
            "no matching session found",
            "no such session",
            "no conversation found with",
            "no conversation found for",
            "no rollout found for thread",
            "conversation not found",
            "conversation expired",
            "thread not found",
            "thread expired",
            "chat not found",
        ]) {
            Some(Self::SessionExpired)
        } else if mentions(&[
            "prompt is too long",
            "prompt too long",
            "input too long",
            "context overflow",
            "context too long",
        ]) || (mentions(&["context length", "context window", "context limit"])
            && mentions(&[
                "exceed",
                "too long",
                "too large",
                "reached",
                "out of room",
                "window full",
                "window is full",
                "full context",
                "exhausted",
                "does not fit",
                "requested",
                "overflow",
            ]))
        {
            Some(Self::Context)
        } else if mentions(&[
            "max tokens",
            "max output tokens",
            "max turns",
            "turn limit",
            "max completion tokens",
            "max budget",
            "budget exhausted",
            "output token limit",
            "maximum number of turns",
            "maximum output tokens",
            "max iterations",
        ]) {
            Some(Self::TurnLimit)
        } else if mentions(&[
            "rate limit",
            "usage limit",
            "billing error",
            "spend limit",
            "spend cap",
            "hit your limit",
            "hit the limit",
            "reached your limit",
            "quota exceeded",
            "exceeded your quota",
            "exceeded your current quota",
            "insufficient quota",
            "quota exhausted",
            "resource exhausted",
            "too many requests",
            "credit balance is too low",
            "out of credits",
            "token limit",
            "tokens exhausted",
            "out of tokens",
            "weekly limit",
            "daily limit",
            "session limit reached",
        ]) {
            Some(Self::Capacity)
        } else if text.trim() == "unavailable"
            || mentions(&[
                "service unavailable",
                "service is unavailable",
                "temporarily unavailable",
                "server error",
                "server unavailable",
                "overloaded",
                "bad gateway",
                "gateway timeout",
                "timeout error",
                "server is at capacity",
                "high demand",
            ])
        {
            Some(Self::Unavailable)
        } else if mentions(&[
            "network is unreachable",
            "network unreachable",
            "network connection was lost",
            "network error",
            "connection reset",
            "connection refused",
            "connection timed out",
            "connection closed before",
            "stream disconnected",
            "error sending request for url",
            "temporary failure in name resolution",
            "failed to lookup address",
            "api connection error",
            "apiconnectionerror",
            "econnreset",
            "econnrefused",
            "etimedout",
            "enetunreach",
            "enetdown",
            "ehostunreach",
            "eai again",
            "getaddrinfo enotfound",
        ]) {
            Some(Self::Network)
        } else {
            None
        }
    }
}
