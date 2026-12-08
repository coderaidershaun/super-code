//! Provides the skill files of a run through the `super-skills` binary, to support
//! configs that name skills so that every vendor's agent is handed the same files.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

const BINARY: &str = "super-skills";

/// Skills copied into a project, ready for an agent to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ingested {
    /// The version of the library the files came from.
    pub version: String,
    /// The folder that holds one folder for each skill.
    pub dir: PathBuf,
    pub skills: Vec<String>,
}

#[derive(thiserror::Error, Debug)]
pub enum SkillsError {
    #[error(
        "the skills {skills} need `super-skills`, which is not on PATH; install it or use a purpose with no skills"
    )]
    NotInstalled { skills: String },

    #[error("failed to run `super-skills call {tool}`")]
    Run {
        tool: &'static str,
        #[source]
        source: std::io::Error,
    },

    #[error("super-skills refused skill `{skill}` ({code}): {message}")]
    Refused {
        skill: String,
        code: String,
        message: String,
    },

    #[error("super-skills does not hold the skill `{skill}`; it holds: {existing}")]
    UnknownSkill { skill: String, existing: String },

    #[error("`super-skills call {tool}` gave an answer super-code cannot read: {answer}")]
    Answer { tool: &'static str, answer: String },
}

/// Runs one tool of `super-skills` and returns its JSON line and whether the
/// tool answered (exit 0) or refused.
fn call(tool: &'static str, arguments: &Value) -> Result<(Value, bool), SkillsError> {
    let failure = |source| SkillsError::Run { tool, source };
    let mut child = Command::new(BINARY)
        .args(["call", tool])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failure)?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(arguments.to_string().as_bytes())
            .map_err(failure)?;
    }
    let output = child.wait_with_output().map_err(failure)?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    match serde_json::from_str(&text) {
        Ok(answer) => Ok((answer, output.status.success())),
        Err(_) => Err(SkillsError::Answer { tool, answer: text }),
    }
}

fn is_installed() -> bool {
    crate::vendors::probe::find_on_path(BINARY).is_some()
}

/// The names of the skills the library serves.
///
/// # Errors
/// [`SkillsError`] when `super-skills` is missing or does not answer.
pub fn library_names(needed_for: &[String]) -> Result<Vec<String>, SkillsError> {
    if !is_installed() {
        return Err(SkillsError::NotInstalled {
            skills: needed_for.join(", "),
        });
    }
    let (answer, _) = call("head", &json!({"include": ["names"]}))?;
    let names = answer.get("names").and_then(Value::as_array);
    let Some(names) = names else {
        return Err(SkillsError::Answer {
            tool: "head",
            answer: answer.to_string(),
        });
    };
    Ok(names
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect())
}

/// Refuses the first of `skills` the library does not hold. An empty list
/// needs no `super-skills` at all.
///
/// # Errors
/// [`SkillsError::UnknownSkill`], and the errors of [`library_names`].
pub fn check_names(skills: &[String]) -> Result<(), SkillsError> {
    if skills.is_empty() {
        return Ok(());
    }
    let existing = library_names(skills)?;
    match skills.iter().find(|skill| !existing.contains(skill)) {
        Some(unknown) => Err(SkillsError::UnknownSkill {
            skill: unknown.clone(),
            existing: existing.join(", "),
        }),
        None => Ok(()),
    }
}

/// Copies every file of each skill into the store of `super-skills` under
/// `root`, so that a skill's own links to its sibling files resolve.
///
/// # Errors
/// [`SkillsError`] when `super-skills` is missing, or refuses a skill.
pub fn ingest(root: &Path, skills: &[String]) -> Result<Option<Ingested>, SkillsError> {
    if skills.is_empty() {
        return Ok(None);
    }
    check_names(skills)?;
    let mut ingested: Option<Ingested> = None;
    // One call for each skill: a call copies at most 50 files.
    for skill in skills {
        let arguments = json!({"root": root, "items": [{"skill": skill}]});
        let (answer, answered) = call("ingest", &arguments)?;
        let text_at = |key: &str| answer.get(key).and_then(Value::as_str).map(str::to_owned);
        if !answered {
            return Err(SkillsError::Refused {
                skill: skill.clone(),
                code: text_at("code").unwrap_or_default(),
                message: text_at("message").unwrap_or_default(),
            });
        }
        let (Some(version), Some(dir)) = (text_at("version"), text_at("dir")) else {
            return Err(SkillsError::Answer {
                tool: "ingest",
                answer: answer.to_string(),
            });
        };
        let so_far = ingested.get_or_insert(Ingested {
            version,
            dir: PathBuf::from(dir),
            skills: Vec::new(),
        });
        so_far.skills.push(skill.clone());
    }
    Ok(ingested)
}

impl Ingested {
    /// The fixed text put before the caller's prompt: the path of each
    /// skill's `SKILL.md`, never the text of a skill.
    #[must_use]
    pub fn preface(&self) -> String {
        let paths: Vec<String> = self
            .skills
            .iter()
            .map(|skill| format!("- {}", self.dir.join(skill).join("SKILL.md").display()))
            .collect();
        format!(
            "Before you start, read each of these skill files in full and follow them:\n{}\n\
             A skill names its other files as `<skill>/<file>`; those paths start at {}.\n\
             Your task follows.\n\n",
            paths.join("\n"),
            self.dir.display()
        )
    }
}
