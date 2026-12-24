//! Provides everything `super-code` knows about the Cursor CLI's print mode, to
//! support vendor-agnostic runs so that a change in `cursor-agent` is fixed in one file.

use std::collections::HashSet;

use serde_json::Value;

use super::event::{Event, Normaliser, Outcome, Usage, count_at, output_text, string_at};
use super::{
    Effort, Facts, Invocation, PROMPT_SLOT, PromptVia, Refusal, Request, Vendor, VendorName,
};

pub(super) struct Cursor;

static FACTS: Facts = Facts {
    title: "Cursor CLI",
    binary: "cursor-agent",
    proof: "documentation",
    effort: "none of its own: the effort is part of the model id (gpt-5.4-high, \
             claude-opus-4-8-thinking-max). super-code refuses an --effort that the \
             model id does not name",
    models: "an id of `cursor-agent models` (needs a signed-in account), such as \
             gpt-5.4-high or composer-2.5",
    constrains_answer: false,
    refused_schema_keywords: &[],
    example_model: "gpt-5.4-high",
    example_effort: Effort::High,
    harness: None,
    subagent_tools: &[],
    subagent_switch: "none known",
    cost_is_session_total: false,
};

/// The effort a Cursor model id names: `effort=<level>` in the bracket form, or
/// a level among the id's dash-separated words. Cursor writes xhigh both as
/// `xhigh` and as `extra-high`.
fn effort_in_model(model: &str) -> Option<Effort> {
    let id = model.to_ascii_lowercase();
    if let Some((_, parameters)) = id.split_once('[') {
        return parameters
            .trim_end_matches(']')
            .split(',')
            .find_map(|parameter| parameter.trim().strip_prefix("effort="))
            .and_then(Effort::from_stored);
    }
    let words: Vec<&str> = id.split('-').collect();
    words.iter().enumerate().find_map(|(index, word)| {
        let follows_extra = index > 0 && words[index - 1] == "extra";
        match Effort::from_stored(word) {
            Some(Effort::High) if follows_extra => Some(Effort::Xhigh),
            found => found,
        }
    })
}

impl Vendor for Cursor {
    fn name(&self) -> VendorName {
        VendorName::Cursor
    }

    fn facts(&self) -> &'static Facts {
        &FACTS
    }

    fn check(&self, request: &Request<'_>) -> Result<(), Refusal> {
        let Some(effort) = request.effort else {
            return Ok(());
        };
        let named = request.model.and_then(effort_in_model);
        if named == Some(effort) {
            return Ok(());
        }
        let problem = match (request.model, named) {
            (Some(model), Some(named)) => format!(
                "model {model}, which names effort {}, at effort {}",
                named.as_str(),
                effort.as_str()
            ),
            (Some(model), None) => format!(
                "model {model}, which names no effort, at effort {}",
                effort.as_str()
            ),
            (None, _) => format!("effort {} without a model", effort.as_str()),
        };
        Err(Refusal {
            vendor: "cursor",
            problem,
            accepts: format!(
                "an effort only as part of the model id, such as gpt-5.4-{}; \
                 `cursor-agent models` lists the ids",
                effort.as_str()
            ),
        })
    }

    fn invocation(&self, request: &Request<'_>) -> Invocation {
        // `--force` allows every action, `--trust` and `--approve-mcps` answer
        // the two prompts a headless run cannot, and the sandbox is off because
        // the run has all permissions.
        let mut args: Vec<String> = [
            "-p",
            "--output-format",
            "stream-json",
            "--force",
            "--trust",
            "--approve-mcps",
            "--sandbox",
            "disabled",
            "--workspace",
        ]
        .map(str::to_owned)
        .to_vec();
        args.push(request.cwd.display().to_string());
        if let Some(model) = request.model {
            args.extend(["--model".to_owned(), model.to_owned()]);
        }
        if let Some(session) = request.session {
            args.extend(["--resume".to_owned(), session.to_owned()]);
        }
        // After `--`, a prompt that starts with a dash is not read as a flag.
        args.extend(["--".to_owned(), PROMPT_SLOT.to_owned()]);
        let prompt_index = args.len() - 1;
        Invocation {
            args,
            prompt_via: PromptVia::Argument(prompt_index),
            env_remove: Vec::new(),
        }
    }

    fn normaliser(&self) -> Box<dyn Normaliser> {
        Box::new(CursorStream::default())
    }

    fn models(&self) -> Vec<String> {
        vec![
            "not listed here: `cursor-agent models` prints the ids of the signed-in account, \
             and waits for a login when there is none"
                .to_owned(),
        ]
    }
}

#[derive(Default)]
struct CursorStream {
    started: HashSet<String>,
}

impl Normaliser for CursorStream {
    fn read(&mut self, line: &Value, outcome: &mut Outcome) -> Vec<Event> {
        outcome.session_if_missing(string_at(line, "session_id"));
        match line.get("type").and_then(Value::as_str) {
            Some("system") => {
                if line["subtype"] == "init" {
                    outcome.session_if_missing(string_at(line, "session_id"));
                }
                // The display name of the model, not the id that was passed.
                outcome.model = string_at(line, "model").or(outcome.model.take());
                Vec::new()
            }
            Some("assistant") => assistant_text(line).into_iter().collect(),
            Some("tool_call") => self.tool(line),
            Some("result") => result_events(line, outcome),
            Some("error") => {
                outcome.failed = true;
                outcome.interruption = super::Interruption::reason(line).or(outcome.interruption);
                let message = string_at(line, "message")
                    .or_else(|| output_text(&line["error"]))
                    .unwrap_or_else(|| "cursor-agent reported an error".to_owned());
                vec![Event::Error { message }]
            }
            _ => Vec::new(),
        }
    }
}

fn assistant_text(line: &Value) -> Option<Event> {
    let blocks = line.pointer("/message/content")?.as_array()?;
    let texts: Vec<String> = blocks
        .iter()
        .filter_map(|block| string_at(block, "text"))
        .collect();
    let text = texts.concat();
    (!text.is_empty()).then_some(Event::Text { text })
}

impl CursorStream {
    /// `tool_call` holds one key that names the tool (`readToolCall`,
    /// `shellToolCall`, or `function` with the name inside), with `args` and,
    /// once completed, `result`.
    fn tool(&mut self, line: &Value) -> Vec<Event> {
        let Some(id) = string_at(line, "call_id") else {
            return Vec::new();
        };
        let call = line
            .get("tool_call")
            .and_then(Value::as_object)
            .and_then(|call| call.iter().next());
        let Some((key, body)) = call else {
            return Vec::new();
        };
        let mut events = Vec::new();
        if self.started.insert(id.clone()) {
            let function_name = string_at(body, "name").filter(|_| key == "function");
            events.push(Event::ToolCall {
                id: id.clone(),
                name: function_name.unwrap_or_else(|| key.clone()),
                input: body
                    .get("args")
                    .or_else(|| body.get("arguments"))
                    .cloned()
                    .unwrap_or(Value::Null),
            });
        }
        if line.get("subtype").and_then(Value::as_str) == Some("completed") {
            let result = body.get("result");
            let success = result.and_then(|result| result.get("success"));
            events.push(Event::ToolResult {
                id,
                output: success.or(result).and_then(output_text),
                is_error: success.is_none(),
            });
        }
        events
    }
}

fn result_events(line: &Value, outcome: &mut Outcome) -> Vec<Event> {
    let terminal = super::Interruption::reason(&line["stop_reason"])
        .or_else(|| super::Interruption::reason(&line["subtype"]));
    outcome.final_message = string_at(line, "result");
    if let Some(usage) = line.get("usage") {
        outcome.usage = Usage {
            input_tokens: count_at(usage, "inputTokens"),
            output_tokens: count_at(usage, "outputTokens"),
            cache_read_tokens: count_at(usage, "cacheReadTokens"),
            cache_write_tokens: count_at(usage, "cacheWriteTokens"),
            reasoning_tokens: None,
        };
    }
    outcome.failed = line["is_error"] == true
        || line["subtype"]
            .as_str()
            .is_some_and(|subtype| subtype.starts_with("error"));
    if !outcome.failed {
        outcome.session(string_at(line, "session_id"));
        outcome.interruption = terminal;
        return Vec::new();
    }
    outcome.interruption = terminal
        .or_else(|| super::Interruption::reason(line))
        .or_else(|| super::Interruption::reason(&line["result"]))
        .or(outcome.interruption);
    let message = outcome
        .final_message
        .clone()
        .or_else(|| output_text(&line["error"]))
        .unwrap_or_else(|| "cursor-agent ended with an error".to_owned());
    vec![Event::Error { message }]
}
