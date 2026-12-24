//! Provides everything `super-code` knows about the Antigravity CLI's print mode,
//! to support vendor-agnostic runs so that a change in `agy` is fixed in one file.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use serde_json::Value;

use super::Interruption;
use super::event::{Event, Normaliser, Outcome, Usage, count_at, output_text, string_at};
use super::probe::output_within;
use super::{
    AGENTS_SKILL_PATH, AGENTS_SKILL_TEXT, Effort, Facts, Harness, Invocation, PROMPT_SLOT,
    PromptVia, Refusal, Request, Vendor, VendorName,
};

pub(super) struct Agy;

static FACTS: Facts = Facts {
    title: "Antigravity CLI",
    binary: "agy",
    proof: "real-run",
    effort: "--effort <level> beside a base model id. Hydrogen and Neon accept low to \
             xhigh, Carbon accepts low to high. Orchestrator has no independent effort. \
             An id ending in a level (gemini-4-hydrogen-low) must agree with --effort",
    models: "a base id such as gemini-4-hydrogen with --effort, or a full id of `agy models` \
             such as gemini-4-hydrogen-low",
    constrains_answer: true,
    refused_schema_keywords: &[],
    example_model: "gemini-4-hydrogen",
    example_effort: Effort::Low,
    harness: Some(Harness {
        marker: "ANTIGRAVITY_AGENT",
        effort_variable: None,
        attended_variable: None,
        entry_path: AGENTS_SKILL_PATH,
        entry_text: AGENTS_SKILL_TEXT,
        master_path: super::AGENTS_MASTER_PATH,
        master_text: super::AGENTS_MASTER_TEXT,
    }),
    subagent_tools: &[
        "invoke_subagent",
        "define_subagent",
        "manage_subagents",
        "browser_subagent",
    ],
    subagent_switch: "no dedicated switch in agy 1.5.30. Use the CLI policy and inspect tool events",
    cost_is_session_total: false,
};

/// A decision needs only its prompt. These deny rules last for this invocation
/// and do not change the person's settings.
const DECISION_SETTINGS: &str = concat!(
    r#"{"permissions":{"deny":["read_file(*)","write_file(*)","command(*)","#,
    r#""mcp(*)","read_url(*)","execute_url(*)"]}}"#,
);

/// The effort a model id ends in, as `agy models` writes its ids.
fn effort_in_model(model: &str) -> Option<Effort> {
    let (_, last) = model.rsplit_once('-')?;
    Effort::from_stored(last)
}

impl Vendor for Agy {
    fn name(&self) -> VendorName {
        VendorName::Agy
    }

    fn facts(&self) -> &'static Facts {
        &FACTS
    }

    fn interactive_session_id(&self) -> Option<String> {
        std::env::var("ANTIGRAVITY_CONVERSATION_ID").ok()
    }

    fn check(&self, request: &Request<'_>) -> Result<(), Refusal> {
        let (Some(model), Some(effort)) = (request.model, request.effort) else {
            return Ok(());
        };
        // Antigravity's built-in planner/executor pair chooses two efforts
        // internally. A single requested level cannot describe such a run.
        if model == "gemini-pro-orchestrator" || model.starts_with("gemini-pro-orchestrator-") {
            return Err(Refusal {
                vendor: "agy",
                problem: format!("model {model} at effort {}", effort.as_str()),
                accepts: "an individual model from `agy models` with adjustable effort".to_owned(),
            });
        }
        let stated = effort_in_model(model);
        let base = match (stated, model.rsplit_once('-')) {
            (Some(_), Some((base, _))) => base,
            _ => model,
        };
        // Catch invalid routes in `config check` before paying for the job.
        // Leave other model families and new ids to the installed agy.
        let levels: &[Effort] = match base {
            "gemini-4-hydrogen" | "gemini-4-neon" => &Effort::ALL[..4],
            "gemini-4-carbon" => &Effort::ALL[..3],
            _ => &Effort::ALL,
        };
        if !levels.contains(&effort) {
            return Err(Refusal {
                vendor: "agy",
                problem: format!("model {model} at effort {}", effort.as_str()),
                accepts: format!("{} for {base}", Effort::list(levels)),
            });
        }
        match stated {
            Some(stated) if stated != effort => Err(Refusal {
                vendor: "agy",
                problem: format!(
                    "model {model}, which states effort {}, at effort {}",
                    stated.as_str(),
                    effort.as_str()
                ),
                accepts: format!(
                    "the base model id without -{} beside --effort, or the same level in both",
                    stated.as_str()
                ),
            }),
            _ => Ok(()),
        }
    }

    fn invocation(&self, request: &Request<'_>) -> Invocation {
        // `-p <prompt>` takes the next word whatever it is, and a prompt that
        // starts with a dash would be read as a flag; the attached form is safe.
        let mut args = vec![
            format!("--print={PROMPT_SLOT}"),
            "--output-format".to_owned(),
            "stream-json".to_owned(),
        ];
        match request.answer_schema {
            Some(schema) => args.extend([
                "--json-schema".to_owned(),
                schema.file.display().to_string(),
                "--disable-slash-commands".to_owned(),
                "--sandbox".to_owned(),
                "--settings".to_owned(),
                DECISION_SETTINGS.to_owned(),
            ]),
            None => args.push("--dangerously-skip-permissions".to_owned()),
        }
        if let Some(model) = request.model {
            args.extend(["--model".to_owned(), model.to_owned()]);
        }
        let stated_by_model = request.model.and_then(effort_in_model);
        if let Some(effort) = request.effort
            && stated_by_model.is_none()
        {
            args.extend(["--effort".to_owned(), effort.as_str().to_owned()]);
        }
        if let Some(session) = request.session {
            args.extend(["--conversation".to_owned(), session.to_owned()]);
        }
        Invocation {
            args,
            prompt_via: PromptVia::Argument(0),
            env_remove: Vec::new(),
        }
    }

    fn normaliser(&self) -> Box<dyn Normaliser> {
        Box::new(AgyStream::default())
    }

    fn models(&self) -> Vec<String> {
        match output_within("agy", &["models"], Duration::from_secs(20)) {
            Some(listing) => model_lines(&listing),
            None => vec!["`agy models` gave no list; run it to see why".to_owned()],
        }
    }
}

/// Folds the ids of `agy models` (`<id>\t<title>` lines) into one line for
/// each base model with the efforts it has.
fn model_lines(listing: &str) -> Vec<String> {
    let mut bases: Vec<String> = Vec::new();
    let mut efforts: HashMap<String, Vec<&'static str>> = HashMap::new();
    let ids = listing
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(id, _)| id);
    for id in ids {
        let (base, effort) = match (id.rsplit_once('-'), effort_in_model(id)) {
            (Some((base, _)), Some(effort)) => (base, Some(effort)),
            _ => (id, None),
        };
        if !efforts.contains_key(base) {
            bases.push(base.to_owned());
        }
        let levels = efforts.entry(base.to_owned()).or_default();
        levels.extend(effort.map(Effort::as_str));
    }
    bases
        .iter()
        .map(|base| match efforts.get(base) {
            Some(levels) if !levels.is_empty() => {
                let ordered: Vec<&str> = Effort::ALL
                    .iter()
                    .map(|effort| effort.as_str())
                    .filter(|level| levels.contains(level))
                    .collect();
                format!("{base} efforts={}", ordered.join(","))
            }
            _ => format!("{base} efforts=none"),
        })
        .collect()
}

#[derive(Default)]
struct AgyStream {
    /// Text of each agent response so far, by step index: agy streams a
    /// response in pieces, and one whole message is reported when it is done.
    responses: HashMap<u64, String>,
    started_tools: HashSet<u64>,
    ended_tools: HashSet<u64>,
    /// The steps whose usage is in the tally, so a step reported twice counts once.
    counted_steps: HashSet<u64>,
}

impl Normaliser for AgyStream {
    fn partial_message(&mut self) -> Option<String> {
        let last = self.responses.keys().max().copied()?;
        self.responses.remove(&last).filter(|text| !text.is_empty())
    }

    fn read(&mut self, line: &Value, outcome: &mut Outcome) -> Vec<Event> {
        if let Some(children) = line["step_update"]["subagent_info"]["subagents"].as_array() {
            for child in children {
                outcome.native_session(&child["conversation_id"]);
            }
        }
        // Step numbers, totals and final responses are local to each
        // conversation. Keep child traffic in the raw log and directory.
        if [line, &line["step_update"], &line["result"]]
            .iter()
            .any(|part| outcome.is_native(&part["conversation_id"]))
        {
            return Vec::new();
        }
        match line.get("event").and_then(Value::as_str) {
            Some("init") => {
                outcome.session_if_missing(string_at(line, "conversation_id"));
                outcome.model = line
                    .pointer("/init/model")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                Vec::new()
            }
            Some("step_update") => line
                .get("step_update")
                .map(|step| {
                    outcome.session_if_missing(string_at(step, "conversation_id"));
                    self.count(step, outcome);
                    self.step(step)
                })
                .unwrap_or_default(),
            Some("result") => line
                .get("result")
                .map(|result| result_events(result, outcome))
                .unwrap_or_default(),
            Some("error") => {
                outcome.failed = true;
                outcome.session_if_missing(string_at(line, "conversation_id"));
                outcome.interruption = Interruption::reason(line).or(outcome.interruption);
                let message = output_text(&line["error"])
                    .or_else(|| string_at(line, "message"))
                    .unwrap_or_else(|| "agy reported an error".to_owned());
                vec![Event::Error { message }]
            }
            _ => Vec::new(),
        }
    }
}

impl AgyStream {
    /// Agy reports the usage of each model call on the step that made it,
    /// once the step is done; the run's tally is their sum.
    fn count(&mut self, step: &Value, outcome: &mut Outcome) {
        let (Some(index), Some(usage)) = (count_at(step, "step_index"), step.get("usage")) else {
            return;
        };
        if !self.counted_steps.insert(index) {
            return;
        }
        let tally = outcome.turns.take().unwrap_or_default();
        outcome.turns = Some(tally.plus(&usage_of(usage)));
    }

    fn step(&mut self, step: &Value) -> Vec<Event> {
        let Some(index) = count_at(step, "step_index") else {
            return Vec::new();
        };
        let state = step
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match step.get("step_type").and_then(Value::as_str) {
            Some("agent_response") => {
                let text = self.responses.entry(index).or_default();
                text.push_str(
                    step.get("text_delta")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                );
                if state == "ACTIVE" {
                    return Vec::new();
                }
                let text = self.responses.remove(&index).unwrap_or_default();
                let text = text.trim_end_matches('\n');
                if text.is_empty() {
                    return Vec::new();
                }
                vec![Event::Text {
                    text: text.to_owned(),
                }]
            }
            Some("tool") => self.tool(step, index, state),
            _ if step.get("subagent_info").is_some_and(Value::is_object) => {
                self.tool(step, index, state)
            }
            _ => Vec::new(),
        }
    }

    fn tool(&mut self, step: &Value, index: u64, state: &str) -> Vec<Event> {
        let id = index.to_string();
        let mut events = Vec::new();
        if self.started_tools.insert(index) {
            let subagent = step.get("subagent_info").filter(|info| info.is_object());
            let name = match subagent {
                Some(_) => "invoke_subagent".to_owned(),
                None => string_at(step, "tool_name")
                    .or_else(|| string_at(&step["tool_info"], "name"))
                    .unwrap_or_default(),
            };
            events.push(Event::ToolCall {
                id: id.clone(),
                name,
                input: subagent
                    .or_else(|| step.pointer("/tool_info/parameters"))
                    .cloned()
                    .unwrap_or(Value::Null),
            });
        }
        if state != "ACTIVE" && self.ended_tools.insert(index) {
            let error = step
                .pointer("/tool_info/error")
                .filter(|value| !value.is_null());
            events.push(Event::ToolResult {
                id,
                output: error
                    .and_then(|value| string_at(value, "message"))
                    .or_else(|| step.pointer("/tool_info/output").and_then(output_text))
                    .or_else(|| error.and_then(output_text))
                    // The child conversation ids can arrive after the call.
                    .or_else(|| {
                        step.get("subagent_info")
                            .filter(|v| v.is_object())
                            .map(Value::to_string)
                    }),
                is_error: state != "DONE" || error.is_some(),
            });
        }
        events
    }
}

/// One usage object of agy, on a step or on the result, in the common meaning.
fn usage_of(usage: &Value) -> Usage {
    Usage {
        input_tokens: count_at(usage, "input_tokens"),
        output_tokens: count_at(usage, "output_tokens"),
        cache_read_tokens: count_at(usage, "cache_read_tokens"),
        cache_write_tokens: None,
        reasoning_tokens: count_at(usage, "thinking_tokens"),
    }
}

fn result_events(result: &Value, outcome: &mut Outcome) -> Vec<Event> {
    // A schema run can concatenate several draft answers in `response`.
    // Only the terminal structured value names the answer agy selected.
    outcome.final_message = result
        .get("structured_output")
        .filter(|value| !value.is_null())
        .map(Value::to_string)
        .or_else(|| string_at(result, "response"))
        .map(|response| response.trim_end_matches('\n').to_owned())
        .filter(|response| !response.is_empty());
    if let Some(usage) = result.get("usage") {
        outcome.usage = usage_of(usage);
    }
    let terminal = ["finished_reason", "finish_reason", "status", "error"]
        .iter()
        .find_map(|key| Interruption::reason(&result[*key]));
    outcome.failed = result["status"] != "SUCCESS";
    if !outcome.failed {
        outcome.session(string_at(result, "conversation_id"));
        outcome.interruption = terminal;
        return Vec::new();
    }
    outcome.session_if_missing(string_at(result, "conversation_id"));
    outcome.interruption = terminal
        .or_else(|| Interruption::reason(result))
        .or(outcome.interruption);
    let message = output_text(&result["error"])
        .or_else(|| string_at(result, "message"))
        .unwrap_or_else(|| "agy ended without success and gave no error".to_owned());
    vec![Event::Error { message }]
}
