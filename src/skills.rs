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

    #[error("failed to read the decision skill at {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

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

/// The most files one `ingest` call names. `super-skills` refuses a call whose
/// answer, one absolute path for each file, passes 10,000 bytes; ten files
/// stay below that under any root the system allows.
const FILES_PER_CALL: usize = 10;

/// What `describe` says of one skill that a copy needs.
struct Detail {
    /// Each file of the skill beside its `SKILL.md`.
    files: Vec<String>,
    /// The skills its text sends a reader to.
    links: Vec<String>,
}

fn refused(skill: &str, answer: &Value) -> SkillsError {
    let text_at = |key: &str| answer.get(key).and_then(Value::as_str).unwrap_or_default();
    SkillsError::Refused {
        skill: skill.to_owned(),
        code: text_at("code").to_owned(),
        message: text_at("message").to_owned(),
    }
}

fn describe(skill: &str) -> Result<Detail, SkillsError> {
    let (answer, answered) = call("describe", &json!({"skills": [skill]}))?;
    if !answered {
        return Err(refused(skill, &answer));
    }
    let detail = answer
        .pointer("/skills/0")
        .ok_or_else(|| SkillsError::Answer {
            tool: "describe",
            answer: answer.to_string(),
        })?;
    let texts = |values: Option<&Value>, key: Option<&str>| -> Vec<String> {
        let values = values.and_then(Value::as_array);
        let text = |value: &Value| match key {
            Some(key) => value.get(key).and_then(Value::as_str).map(str::to_owned),
            None => value.as_str().map(str::to_owned),
        };
        values.into_iter().flatten().filter_map(text).collect()
    };
    Ok(Detail {
        files: texts(detail.get("files"), Some("path")),
        links: texts(detail.get("links"), None),
    })
}

/// Copies every file of each skill, and of each skill it links to, into the
/// store of `super-skills` under `root`, so that every `<skill>/<file>` a
/// skill's text names resolves there.
///
/// # Errors
/// [`SkillsError`] when `super-skills` is missing, or refuses a skill.
pub fn ingest(root: &Path, skills: &[String]) -> Result<Option<Ingested>, SkillsError> {
    if skills.is_empty() {
        return Ok(None);
    }
    check_names(skills)?;
    let mut ingested: Option<Ingested> = None;
    // The named skills first, then each skill that one of them links to, once.
    let mut copied: Vec<String> = skills.to_vec();
    let mut next = 0;
    while let Some(skill) = copied.get(next).cloned() {
        next += 1;
        let detail = describe(&skill)?;
        for link in detail.links {
            if !copied.contains(&link) {
                copied.push(link);
            }
        }
        let files: Vec<&str> = std::iter::once("SKILL.md")
            .chain(detail.files.iter().map(String::as_str))
            .collect();
        for files in files.chunks(FILES_PER_CALL) {
            let items: Vec<Value> = files
                .iter()
                .map(|file| json!({"skill": skill, "file": file}))
                .collect();
            let (answer, answered) = call("ingest", &json!({"root": root, "items": items}))?;
            if !answered {
                return Err(refused(&skill, &answer));
            }
            let text_at = |key: &str| answer.get(key).and_then(Value::as_str).map(str::to_owned);
            let (Some(version), Some(dir)) = (text_at("version"), text_at("dir")) else {
                return Err(SkillsError::Answer {
                    tool: "ingest",
                    answer: answer.to_string(),
                });
            };
            ingested.get_or_insert(Ingested {
                version,
                dir: PathBuf::from(dir),
                skills: skills.to_vec(),
            });
        }
    }
    Ok(ingested)
}

impl Ingested {
    /// A schema-only decision cannot open a skill with a tool. Supply the
    /// exact installed text in config order, without exposing a working tree.
    ///
    /// # Errors
    /// A skill's entry file could not be read.
    pub fn inline(&self) -> Result<String, SkillsError> {
        self.with_rules("Follow these skills for the structured answer. Use no tools.\n".into())
    }

    /// Supply the actual standards even when the vendor does not report file reads.
    pub(crate) fn inspection(&self) -> Result<String, SkillsError> {
        self.with_rules(format!("Apply these inspection rules to the job's diff. Read any supporting files relative to {}. Report findings with evidence.\n", self.dir.display()))
    }

    fn with_rules(&self, mut text: String) -> Result<String, SkillsError> {
        for name in &self.skills {
            let path = self.dir.join(name).join("SKILL.md");
            let skill = std::fs::read_to_string(&path)
                .map_err(|source| SkillsError::Read { path, source })?;
            text.push_str(&format!("\n{skill}\n"));
        }
        text.push_str("Your task follows.\n\n");
        Ok(text)
    }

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
