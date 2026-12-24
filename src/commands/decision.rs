//! Provides JSON Schema checks for vendor replies, to support structured decisions so that
//! callers can parse the answer from any provider.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use jsonschema::Validator;
use serde_json::{Deserializer, Value};

use super::config::configs_of;
use super::profile;
use super::run::read_prompt;
use super::run::{Execution, Finished, JOB_VARIABLE, Plan, execute};
use super::stdout::print_line_to_stdout;
use super::store_options::StoreOptions;
use crate::error::Error;
use crate::store::Store;
use crate::vendors::AnswerSchema;
use crate::vendors::event::Status;

/// The steps of the workflow at which super-code asks a decision of its own,
/// recorded with each run so that a view can say what the decision is for.
pub mod step {
    /// Does the person's request need rewriting for the lead's model, and the rewrite.
    pub const FIT_REQUEST: &str = "fit-request";
    /// Does an orchestrator's job need rewriting for its model, and the rewrite.
    pub const FIT_JOB: &str = "fit-job";
    /// The same for a prompt given to `run --fit-prompt improve`.
    pub const FIT_PROMPT: &str = "fit-prompt";
    /// How many orchestrators the brief needs.
    pub const COUNT_ORCHESTRATORS: &str = "count-orchestrators";
    /// An agent's own question, through `super-code decision`.
    pub const ASK: &str = "ask";
    pub(in crate::commands) const REVIEW_VALIDATION: &str = "review-validation";
}

/// `text` cut to at most `limit` characters, with `…` as its last when cut.
pub(in crate::commands) fn cut_label(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let kept: String = text.chars().take(limit.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

/// The label of an attempt: a retry keeps the label's words, cut so that
/// `, retry <n>` still fits a label.
fn attempt_label(label: Option<&str>, attempt: u32) -> Option<String> {
    match (attempt, label) {
        (0, label) => label.map(str::to_owned),
        (_, Some(label)) => {
            let suffix = format!(", retry {attempt}");
            let room = super::run::LABEL_LIMIT - suffix.chars().count();
            Some(format!("{}{suffix}", cut_label(label, room)))
        }
        (_, None) => Some(format!("retry {attempt}")),
    }
}

/// Put after the fault when an answer is sent back; the session has the schema.
const RETRY_RULE: &str = "Answer again with one JSON value that fits it, and nothing else.";

/// The purpose whose vendor, model and effort answer every decision.
pub const PURPOSE: &str = "system-1";

/// Bound each internal classification or rewrite. A CLI that never returns
/// must not block the launch or recovery of an unattended job indefinitely.
pub(super) const CHECK_SECONDS: u64 = 180;

/// Put after the text for a vendor with no schema option of its own.
const ANSWER_RULE: &str = "Answer with one JSON value that fits this JSON Schema, and nothing \
                           else: no prose, no code fence.";

/// Get a small decision as JSON that fits a JSON Schema, or fail; never free text.
#[derive(clap::Args)]
#[command(after_help = "\
The purpose `system-1` of the config says which vendor, model and effort answer.

stdout is exactly one line, the JSON value that fits the schema, and only when there is one.
super-code checks the answer against the schema itself, whichever vendor gave it. An answer
that does not fit is sent back to the same vendor session with the reason, up to --retries
times. Each attempt is recorded as a run of purpose system-1.

The agent gets no tools where the vendor can turn them off, and it works in an empty
temporary directory, not in the current one.

Pass --label with a few words that say what the question is for, such as `did the checks
pass?`, so that `super-code watch` shows it; a retry keeps the label and adds `, retry <n>`.

Exit status: 0 with the answer on stdout; 1 with nothing on stdout and one line on stderr.")]
pub struct DecisionOptions {
    /// The text to decide about; without it the text is read from stdin
    #[arg(long, value_name = "TEXT")]
    prompt: Option<String>,

    /// The JSON Schema the answer must fit, as text
    #[arg(long, value_name = "SCHEMA", required_unless_present = "format_file")]
    format: Option<String>,

    /// Read the JSON Schema from this file
    #[arg(long, value_name = "FILE", conflicts_with = "format")]
    format_file: Option<PathBuf>,

    /// The config to read the purpose system-1 from [default: inherited or local selection]
    #[arg(long, value_name = "NAME")]
    config: Option<String>,

    /// A few words that say what the question is for, shown by `super-code watch` (at most 40 characters)
    #[arg(long, value_parser = super::run::short_label)]
    label: Option<String>,

    /// How many times an answer that does not fit is sent back
    #[arg(long, value_name = "COUNT", default_value_t = 2)]
    retries: u32,

    /// Stop an attempt when it takes longer than this
    #[arg(long, value_name = "SECONDS")]
    timeout: Option<u64>,

    #[command(flatten)]
    store: StoreOptions,
}

/// # Errors
/// [`Error::FormatNotJson`] and [`Error::FormatNotSchema`] before any vendor
/// starts, [`Error::NoDecision`] when no attempt gave a fitting answer, and
/// the errors of reading the text, of the config and of a run.
pub fn run(cwd: &Path, options: DecisionOptions) -> Result<(), Error> {
    let schema_text = schema_text(&options)?;
    let schema: Value =
        serde_json::from_str(&schema_text).map_err(|source| Error::FormatNotJson { source })?;
    validator(&schema)?;
    let text = read_prompt(options.prompt.as_deref(), None)?;
    let store = options.store.open(cwd)?;
    let decided = decide(
        profile::project(cwd, &store),
        &store,
        &Ask {
            purpose: PURPOSE,
            label: options.label.as_deref(),
            step: Some(step::ASK),
            config: &profile::inherited(profile::project(cwd, &store), options.config.as_deref())?,
            text: &text,
            schema: &schema,
            retries: options.retries,
            timeout_seconds: options.timeout,
            job: None,
            generation: None,
        },
    )?;
    print_line_to_stdout(&decided.answer.to_string())
}

/// One answer to get from the agent of a purpose, held to a schema.
pub(in crate::commands) struct Ask<'a> {
    pub(in crate::commands) purpose: &'a str,
    /// A few words that tell this decision from others of its purpose.
    pub(in crate::commands) label: Option<&'a str>,
    /// The step of the workflow the decision belongs to, from [`step`].
    pub(in crate::commands) step: Option<&'a str>,
    pub(in crate::commands) config: &'a str,
    pub(in crate::commands) text: &'a str,
    pub(in crate::commands) schema: &'a Value,
    pub(in crate::commands) retries: u32,
    pub(in crate::commands) timeout_seconds: Option<u64>,
    /// The job the decision is for, so that its runs show under the job;
    /// `None` takes the job of the caller's environment, if any.
    pub(in crate::commands) job: Option<&'a str>,
    /// A surrounding run can already have pinned this before fitting.
    pub(in crate::commands) generation: Option<i64>,
}

/// A fitting answer and the run that gave it.
pub(in crate::commands) struct Decided {
    pub(in crate::commands) answer: Value,
    pub(in crate::commands) run: i64,
}

fn validator(schema: &Value) -> Result<Validator, Error> {
    jsonschema::validator_for(schema).map_err(|error| Error::FormatNotSchema {
        reason: error.to_string(),
    })
}

/// Asks the purpose's agent until it gives a value that fits the schema, or
/// the retries are spent. Each attempt is a recorded run.
///
/// # Errors
/// [`Error::FormatNotSchema`], [`Error::NoDecision`] when no attempt gave a
/// fitting answer, and the errors of the config and of a run.
pub(in crate::commands) fn decide(
    cwd: &Path,
    store: &Store,
    ask: &Ask<'_>,
) -> Result<Decided, Error> {
    let validator = validator(ask.schema)?;
    let resolved = configs_of(cwd)?.resolve(ask.config, ask.purpose)?;
    let vendor = resolved.agent.vendor.vendor();
    // One line, so that it sits in the prompt and in a command line the same way.
    let schema_text =
        without_keywords(ask.schema, vendor.facts().refused_schema_keywords, false).to_string();

    let scratch = Scratch::create()?;
    let answer_schema = AnswerSchema {
        text: &schema_text,
        file: &scratch.schema_file(&schema_text)?,
    };
    let rule = match vendor.facts().constrains_answer {
        true => String::new(),
        false => format!("\n\n{ANSWER_RULE}\n{schema_text}"),
    };

    let mut prompt = format!("{}{rule}", ask.text);
    let job = ask.job.map(str::to_owned).or_else(|| {
        std::env::var(JOB_VARIABLE)
            .ok()
            .filter(|job| !job.is_empty())
    });
    // A decision uses an isolated directory, but its caller still owns
    // the run. A packet stop must reach a classifier or improver as well.
    let packet = super::run::inherited_packet(store)?;
    if let (Some(packet), Some(job)) = (&packet, &job)
        && packet.job != *job
    {
        return Err(Error::CheckRefused {
            reason: "the decision belongs to another job".to_owned(),
        });
    }
    let job = job.or_else(|| packet.as_ref().map(|p| p.job.clone()));
    // All retries belong to the same command, including the interval
    // between a rejected answer and the next recorded attempt.
    let generation = match ask.generation {
        Some(version) => Some(version),
        None => super::run::generation(store, job.as_deref())?,
    };
    let mut previous: Option<Finished> = None;
    for attempt in 0..=ask.retries {
        let label = attempt_label(ask.label, attempt);
        let plan = Plan {
            step: ask.step.map(str::to_owned),
            recovering_worker: false,
            purpose: resolved.purpose.clone(),
            label,
            config: resolved.config.clone(),
            config_file: resolved.file.clone(),
            vendor,
            model: resolved.agent.model.clone(),
            effort: resolved.agent.effort,
            overridden: None,
            skills: resolved.agent.skills.clone(),
            skills_from: "config".to_owned(),
            role: None,
            why: None,
            skills_version: None,
            cwd: scratch.work.clone(),
            session: previous.as_ref().and_then(|run| run.session_id.clone()),
            job: job.clone(),
            generation,
            packet: packet.clone(),
            packet_owner: None,
            checkpoint_after: None,
        };
        let finished = execute(Execution {
            store,
            plan,
            prompt,
            allow_inexact: false,
            output: super::run::Output::Silent,
            timeout_seconds: ask.timeout_seconds,
            resumed_from: previous.as_ref().map(|run| run.run),
            answer_schema: Some(answer_schema),
            prompt_fit: None,
        })?;

        let fault = match answer_of(&finished, &validator, ask.step) {
            Ok(answer) => {
                return Ok(Decided {
                    answer,
                    run: finished.run,
                });
            }
            Err(fault) => fault,
        };
        // Only an answer that does not fit is worth asking for again, and
        // only the session that gave it knows what it was asked.
        let can_retry = finished.status == Status::Completed && finished.session_id.is_some();
        if !can_retry || attempt == ask.retries {
            return Err(Error::NoDecision {
                run: finished.run,
                reason: fault,
            });
        }
        prompt = format!("That answer does not fit the schema: {fault}. {RETRY_RULE}");
        previous = Some(finished);
    }
    unreachable!("the last attempt returns its answer or its fault")
}

/// `schema` without the keywords a vendor refuses. The names of properties
/// are data, not keywords, so a property that has such a name stays.
fn without_keywords(schema: &Value, keywords: &[&str], is_property_map: bool) -> Value {
    match schema {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(key, _)| is_property_map || !keywords.contains(&key.as_str()))
                .map(|(key, value)| {
                    let holds_properties = !is_property_map && key == "properties";
                    (
                        key.clone(),
                        without_keywords(value, keywords, holds_properties),
                    )
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| without_keywords(item, keywords, false))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn schema_text(options: &DecisionOptions) -> Result<String, Error> {
    match (&options.format, &options.format_file) {
        (Some(text), _) => Ok(text.clone()),
        (None, Some(path)) => fs::read_to_string(path).map_err(|source| Error::Io {
            path: path.clone(),
            source,
        }),
        (None, None) => unreachable!("clap requires --format or --format-file"),
    }
}

/// Parse the whole response before converting to a generic JSON value. A generic
/// parser would keep only the last of two conflicting approval fields.
pub(in crate::commands) fn review_verdict(raw: &str) -> Result<(bool, String), &'static str> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Verdict {
        approve: bool,
        reason: String,
    }
    if !raw.trim_start().starts_with('{') {
        return Err("Invalid review");
    }
    let verdict: Verdict = serde_json::from_str(raw).map_err(|_| "Invalid review")?;
    let reason = verdict.reason.trim();
    if reason.is_empty() {
        return Err("No reason provided");
    }
    Ok((verdict.approve, reason.to_owned()))
}

/// The JSON value of a run's last message when it fits the schema, else why
/// there is none, in words the agent can act on.
fn answer_of(
    finished: &Finished,
    validator: &Validator,
    step: Option<&str>,
) -> Result<Value, String> {
    if finished.status != Status::Completed {
        let status = finished.status.as_str();
        return Err(match &finished.last_error {
            Some(error) => format!("the run {status}: {error}"),
            None => format!("the run {status}"),
        });
    }
    let message = finished.final_message.as_deref().unwrap_or_default();
    // A rejection might quote an example of approval in its explanation.
    let answer = if step == Some(step::REVIEW_VALIDATION) {
        let (approve, reason) = review_verdict(message)?;
        Some(serde_json::json!({ "approve": approve, "reason": reason }))
    } else {
        json_in(message)
    };
    let Some(answer) = answer else {
        return Err("the answer holds no JSON value".to_owned());
    };
    let faults: Vec<String> = validator
        .iter_errors(&answer)
        .take(3)
        .map(|error| match error.instance_path().as_str() {
            "" => error.to_string(),
            path => format!("at {path}: {error}"),
        })
        .collect();
    if faults.is_empty() {
        return Ok(answer);
    }
    Err(faults.join("; "))
}

/// The whole message as JSON, else the first object or array inside it: an
/// agent may wrap its answer in a sentence or a code fence all the same.
fn json_in(message: &str) -> Option<Value> {
    if let Ok(value) = serde_json::from_str(message.trim()) {
        return Some(value);
    }
    message
        .match_indices(['{', '['])
        .find_map(|(start, _)| first_value(&message[start..]))
}

fn first_value(text: &str) -> Option<Value> {
    Deserializer::from_str(text).into_iter().next()?.ok()
}

/// A temporary folder for one decision: an empty directory for the agent to
/// work in, and beside it the schema file for a vendor that reads one. The
/// folder is removed when the decision ends.
struct Scratch {
    root: PathBuf,
    work: PathBuf,
}

impl Scratch {
    fn create() -> Result<Scratch, Error> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        let name = format!("super-code-decision-{}-{nanos}", std::process::id());
        let root = std::env::temp_dir().join(name);
        let work = root.join("work");
        fs::create_dir_all(&work).map_err(|source| Error::Io {
            path: work.clone(),
            source,
        })?;
        // A vendor names its session by the real path of the directory.
        let root = fs::canonicalize(&root).map_err(|source| Error::Io {
            path: root.clone(),
            source,
        })?;
        Ok(Scratch {
            work: root.join("work"),
            root,
        })
    }

    fn schema_file(&self, schema: &str) -> Result<PathBuf, Error> {
        let path = self.root.join("schema.json");
        fs::write(&path, schema).map_err(|source| Error::Io {
            path: path.clone(),
            source,
        })?;
        Ok(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // A folder left in the system's temporary directory harms nothing.
        let _ = fs::remove_dir_all(&self.root);
    }
}
