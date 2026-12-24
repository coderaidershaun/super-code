//! Provides the policy of a project, `.super-code/policy.md`: how its orchestrators use
//! agents, given to each in its prompt, to support one editable source of orchestration
//! judgement so that a person changes how work is done by editing prose, not code.

use std::fs;
use std::path::{Path, PathBuf};

use super::{ConfigError, FOLDER, ensure_folder};
use crate::packets::sha256;

pub const FILE: &str = "policy.md";
pub(super) const DEFAULT_TEXT: &str = include_str!("policy.md");

/// The most words a policy may have: every orchestrator pays for it in every turn.
pub const MAX_WORDS: usize = 2_500;

/// The commands of super-code a policy may name, as `super-code <command>`.
pub const COMMANDS: [&str; 24] = [
    "init",
    "config",
    "watch",
    "codebase",
    "smells",
    "halt",
    "show",
    "sessions",
    "pause",
    "downtime",
    "message",
    "reply",
    "inbox",
    "vendors",
    "start",
    "master",
    "resume",
    "orchestrators",
    "packets",
    "clean",
    "check",
    "tree",
    "run",
    "decision",
];

#[must_use]
pub fn path(project: &Path) -> PathBuf {
    project.join(FOLDER).join(FILE)
}

/// What writing the built-in policy did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    Wrote,
    Unchanged,
    Replaced,
}

impl Written {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Written::Wrote => "wrote",
            Written::Unchanged => "unchanged",
            Written::Replaced => "replaced",
        }
    }
}

/// Writes the built-in policy when the file is missing, or over an edited
/// one with `force`.
///
/// # Errors
/// [`ConfigError::Write`].
pub fn write_default(project: &Path, force: bool) -> Result<Written, ConfigError> {
    let path = path(project);
    let outcome = match fs::read_to_string(&path) {
        Ok(text) if text == DEFAULT_TEXT || !force => return Ok(Written::Unchanged),
        Ok(_) => Written::Replaced,
        Err(_) => Written::Wrote,
    };
    let written =
        ensure_folder(&project.join(FOLDER)).and_then(|()| fs::write(&path, DEFAULT_TEXT));
    written.map_err(|source| ConfigError::Write { path, source })?;
    Ok(outcome)
}

/// The policy the binary carries.
#[must_use]
pub fn built_in() -> &'static str {
    DEFAULT_TEXT
}

/// The project's policy, or the built-in one when the project has none.
#[must_use]
pub fn text(project: &Path) -> String {
    fs::read_to_string(path(project)).unwrap_or_else(|_| DEFAULT_TEXT.to_owned())
}

/// The first 8 hex digits of the policy's sha256, to name it in a report.
#[must_use]
pub fn short_hash(text: &str) -> String {
    sha256(text.as_bytes())[..8].to_owned()
}

/// The section of the decision tree, whose numbered steps `check pattern --step` names.
pub const CHOOSE: &str = "## Choose";

/// The numbered steps of the policy's `## Choose`, each with its text up to the
/// end of its first line, as the file has them now.
#[must_use]
pub fn choose_steps(text: &str) -> Vec<(u32, String)> {
    text.lines()
        .skip_while(|line| line.trim_end() != CHOOSE)
        .skip(1)
        .take_while(|line| !line.starts_with("## "))
        .filter_map(|line| {
            let (number, rest) = line.split_once(". ")?;
            Some((number.parse().ok()?, rest.trim().to_owned()))
        })
        .collect()
}

/// What a program can check of a policy: that it is neither empty nor too long, and
/// that each command it names in code, `` `super-code <command>` ``, exists.
#[must_use]
pub fn faults(text: &str) -> Vec<String> {
    let mut faults = Vec::new();
    let words = text.split_whitespace().count();
    if words == 0 {
        faults.push(
            "it is empty; delete the file to work by the built-in policy, or run \
             `super-code init --force` to write that one again"
                .to_owned(),
        );
    }
    if words > MAX_WORDS {
        faults.push(format!(
            "it has {words} words; at most {MAX_WORDS}, since every orchestrator reads it"
        ));
    }
    let mut unknown: Vec<&str> = text
        .split("`super-code ")
        .skip(1)
        .filter_map(|after| after.split(|c: char| !c.is_ascii_lowercase()).next())
        .filter(|command| !command.is_empty() && !COMMANDS.contains(command))
        .collect();
    unknown.sort_unstable();
    unknown.dedup();
    if !unknown.is_empty() {
        faults.push(format!(
            "it names `super-code {}`, which is no command",
            unknown.join("`, `super-code ")
        ));
    }
    faults
}
