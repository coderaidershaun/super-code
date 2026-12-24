//! Provides everything `super-code` knows about the Codex CLI's `codex exec`, to
//! support vendor-agnostic runs so that a change in `codex` is fixed in one file.

use std::collections::HashSet;
use std::path::PathBuf;

use serde_json::Value;

use super::Interruption;
use super::event::{Event, Normaliser, Outcome, Usage, count_at, output_text, string_at};
use super::{
    AGENTS_SKILL_PATH, AGENTS_SKILL_TEXT, Effort, Facts, Harness, Invocation, PromptVia, Refusal,
    Request, Vendor, VendorName,
};

pub(super) struct Codex;

static FACTS: Facts = Facts {
    title: "Codex CLI",
    binary: "codex",
    proof: "real-run",
    effort: "-c model_reasoning_effort=\"<level>\". Use low, medium, high, xhigh or max where \
             listed. The Codex catalog can include other levels outside this CLI's range",
    models: "a slug of Codex's model catalog, such as gpt-6-luna",
    constrains_answer: true,
    refused_schema_keywords: // Proved by a real run: "uniqueItems is not permitted when strict is true".
    &["uniqueItems"],
    example_model: "gpt-6-luna",
    example_effort: Effort::High,
    // Codex also reads `.agents/skills/`, the folder Antigravity reads.
    harness: Some(Harness {
        marker: "CODEX_THREAD_ID",
        effort_variable: None,
        attended_variable: None,
        entry_path: AGENTS_SKILL_PATH,
        entry_text: AGENTS_SKILL_TEXT,
        master_path: super::AGENTS_MASTER_PATH,
        master_text: super::AGENTS_MASTER_TEXT,
    }),
    subagent_tools: &["collab_tool_call"],
    subagent_switch: "-c agents.enabled=false disables the built-in multi-agent tools",
    cost_is_session_total: false,
};

/// A model of the catalog Codex caches for the signed-in account.
struct CatalogModel {
    slug: String,
    efforts: Vec<String>,
}

/// Codex keeps the account's model list in `models_cache.json` of its home
/// folder. An absent or unreadable cache yields no models, and then nothing
/// can be checked before the run.
fn catalog() -> Vec<CatalogModel> {
    let home = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".codex")));
    let Some(home) = home else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(home.join("models_cache.json")) else {
        return Vec::new();
    };
    let Ok(cache) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let models = cache.get("models").and_then(Value::as_array);
    models
        .map(|models| models.iter().filter_map(catalog_model).collect())
        .unwrap_or_default()
}

fn catalog_model(model: &Value) -> Option<CatalogModel> {
    let levels = model.get("supported_reasoning_levels")?.as_array()?;
    Some(CatalogModel {
        slug: string_at(model, "slug")?,
        efforts: levels
            .iter()
            .filter_map(|level| string_at(level, "effort"))
            .collect(),
    })
}

impl Vendor for Codex {
    fn name(&self) -> VendorName {
        VendorName::Codex
    }

    fn facts(&self) -> &'static Facts {
        &FACTS
    }

    fn interactive_session_id(&self) -> Option<String> {
        let variable = self.facts().harness.as_ref()?.marker;
        std::env::var(variable).ok()
    }

    fn check(&self, request: &Request<'_>) -> Result<(), Refusal> {
        let (Some(model), Some(effort)) = (request.model, request.effort) else {
            return Ok(());
        };
        let catalog = catalog();
        let Some(known) = catalog.iter().find(|known| known.slug == model) else {
            return Ok(());
        };
        if known.efforts.iter().any(|level| level == effort.as_str()) {
            return Ok(());
        }
        Err(Refusal {
            vendor: "codex",
            problem: format!("model {model} at effort {}", effort.as_str()),
            accepts: format!("{} for that model", known.efforts.join(", ")),
        })
    }

    fn invocation(&self, request: &Request<'_>) -> Invocation {
        let mut args = vec!["exec".to_owned()];
        if request.session.is_some() {
            args.push("resume".to_owned());
        }
        args.push("--json".to_owned());
        match request.answer_schema {
            // An answer needs no tool, and Codex has no option that removes
            // its shell, so the shell is held to reading.
            Some(schema) => args.extend([
                "-c".to_owned(),
                "sandbox_mode=\"read-only\"".to_owned(),
                "--output-schema".to_owned(),
                schema.file.display().to_string(),
            ]),
            None => args.push("--dangerously-bypass-approvals-and-sandbox".to_owned()),
        }
        args.push("--skip-git-repo-check".to_owned());
        // Every agent is a `super-code run`: Codex's own sub-agent tools are off.
        args.extend(["-c".to_owned(), "agents.enabled=false".to_owned()]);
        if let Some(model) = request.model {
            args.extend(["-m".to_owned(), model.to_owned()]);
        }
        if let Some(effort) = request.effort {
            let setting = format!("model_reasoning_effort=\"{}\"", effort.as_str());
            args.extend(["-c".to_owned(), setting]);
        }
        match request.session {
            // `codex exec resume` has no `-C`; the session keeps its folder.
            Some(session) => args.push(session.to_owned()),
            None => args.extend(["-C".to_owned(), request.cwd.display().to_string()]),
        }
        // `-` makes Codex read the prompt from stdin.
        args.push("-".to_owned());
        Invocation {
            args,
            prompt_via: PromptVia::Stdin,
            env_remove: Vec::new(),
        }
    }

    fn normaliser(&self) -> Box<dyn Normaliser> {
        Box::new(CodexStream::default())
    }

    fn models(&self) -> Vec<String> {
        let models = catalog();
        if models.is_empty() {
            return vec![
                "no model catalog found; Codex writes models_cache.json in its home folder \
                 after its first signed-in run"
                    .to_owned(),
            ];
        }
        models
            .iter()
            .map(|model| format!("{} efforts={}", model.slug, model.efforts.join(",")))
            .collect()
    }
}

#[derive(Default)]
struct CodexStream {
    /// Items whose start was already reported as a tool call.
    started: HashSet<String>,
    last_error: Option<String>,
}

impl Normaliser for CodexStream {
    fn read(&mut self, line: &Value, outcome: &mut Outcome) -> Vec<Event> {
        // A native collaborator can finish after the caller. Its reply,
        // usage and terminal event belong only in the raw log.
        if outcome.is_native(&line["thread_id"]) {
            return Vec::new();
        }
        let item = line.get("item");
        // A spawn can first report its recipients on completion.
        if let Some(item) = item.filter(|item| item["type"] == "collab_tool_call")
            && let Some(receivers) = item["receiver_thread_ids"].as_array()
        {
            for id in receivers {
                outcome.native_session(id);
            }
        }
        match (line.get("type").and_then(Value::as_str), item) {
            (Some("thread.started"), _) => {
                outcome.session_if_missing(string_at(line, "thread_id"));
                Vec::new()
            }
            (Some("item.started"), Some(item)) => self.tool_call(item).into_iter().collect(),
            (Some("item.completed"), Some(item)) => self.completed(item, outcome),
            (Some("turn.completed"), _) => {
                // A transport error can be followed by a successful retry.
                outcome.failed = false;
                outcome.interruption = line.get("finish_reason").and_then(Interruption::reason);
                if let Some(usage) = line.get("usage") {
                    outcome.usage = usage_of(usage);
                }
                Vec::new()
            }
            (Some("error"), _) => {
                outcome.failed = true;
                outcome.session_if_missing(string_at(line, "thread_id"));
                outcome.interruption = Interruption::reason(line);
                self.error(string_at(line, "message").or_else(|| output_text(&line["error"])))
            }
            (Some("turn.failed"), _) => {
                outcome.failed = true;
                outcome.session_if_missing(string_at(line, "thread_id"));
                let error = &line["error"];
                outcome.interruption = Interruption::reason(line).or(outcome.interruption);
                self.error(
                    string_at(error, "message")
                        .or_else(|| output_text(error))
                        .or_else(|| string_at(line, "message")),
                )
            }
            _ => Vec::new(),
        }
    }
}

impl CodexStream {
    /// Codex reports a failure twice, as `error` and as `turn.failed`; the
    /// second copy of one message is dropped.
    fn error(&mut self, message: Option<String>) -> Vec<Event> {
        let message = message.unwrap_or_else(|| "codex reported an error".to_owned());
        if self.last_error.as_deref() == Some(message.as_str()) {
            return Vec::new();
        }
        self.last_error = Some(message.clone());
        vec![Event::Error { message }]
    }

    /// Every item that is not a message, reasoning or error is a tool at work:
    /// `command_execution`, `file_change`, `mcp_tool_call`, `web_search`.
    fn tool_call(&mut self, item: &Value) -> Option<Event> {
        let id = string_at(item, "id")?;
        let name = string_at(item, "type")?;
        if !self.started.insert(id.clone()) {
            return None;
        }
        let mut input = item.clone();
        if let Some(fields) = input.as_object_mut() {
            for key in ["id", "type", "status", "aggregated_output", "exit_code"] {
                fields.remove(key);
            }
        }
        Some(Event::ToolCall { id, name, input })
    }

    fn completed(&mut self, item: &Value, outcome: &mut Outcome) -> Vec<Event> {
        match item.get("type").and_then(Value::as_str) {
            Some("agent_message") => {
                let Some(text) = string_at(item, "text") else {
                    return Vec::new();
                };
                outcome.final_message = Some(text.clone());
                vec![Event::Text { text }]
            }
            Some("reasoning") | None => Vec::new(),
            Some("error") => {
                outcome.failed = true;
                outcome.interruption = Interruption::reason(item);
                self.error(string_at(item, "message"))
            }
            Some(_) => {
                // A tool that never sent a start line still gets its call.
                let mut events: Vec<Event> = self.tool_call(item).into_iter().collect();
                if let Some(id) = string_at(item, "id") {
                    let output = item.get("aggregated_output").or_else(|| item.get("result"));
                    events.push(Event::ToolResult {
                        id,
                        output: output.and_then(output_text),
                        is_error: item.get("status").and_then(Value::as_str) == Some("failed"),
                    });
                }
                events
            }
        }
    }
}

/// Codex counts cached tokens inside `input_tokens`; the common meaning leaves
/// them out.
fn usage_of(usage: &Value) -> Usage {
    let cached = count_at(usage, "cached_input_tokens");
    Usage {
        input_tokens: count_at(usage, "input_tokens")
            .map(|input| input.saturating_sub(cached.unwrap_or(0))),
        output_tokens: count_at(usage, "output_tokens"),
        cache_read_tokens: cached,
        cache_write_tokens: count_at(usage, "cache_write_input_tokens"),
        reasoning_tokens: count_at(usage, "reasoning_output_tokens"),
    }
}
