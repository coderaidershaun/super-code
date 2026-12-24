//! Provides everything `super-code` knows about GitHub Copilot CLI's prompt mode,
//! to support vendor-agnostic runs so that a change in `copilot` is fixed in one file.

use std::collections::HashSet;

use serde_json::Value;

use super::event::{Event, Normaliser, Outcome, output_text, string_at};
use super::{
    Effort, Facts, Invocation, PROMPT_SLOT, PromptVia, Refusal, Request, Vendor, VendorName,
};

pub(super) struct Copilot;

static FACTS: Facts = Facts {
    title: "GitHub Copilot CLI",
    binary: "copilot",
    proof: "documentation",
    effort: "--effort=<level>. Copilot itself fails the run when the model lacks the level",
    models: "an id of Copilot's supported models, such as claude-haiku-5.5 or gpt-6-luna; \
             the `/model` command of an interactive session lists those of the account",
    constrains_answer: false,
    refused_schema_keywords: &[],
    example_model: "claude-haiku-5.5",
    example_effort: Effort::Low,
    harness: None,
    subagent_tools: &[],
    subagent_switch: "none known",
    cost_is_session_total: false,
};

impl Vendor for Copilot {
    fn name(&self) -> VendorName {
        VendorName::Copilot
    }

    fn facts(&self) -> &'static Facts {
        &FACTS
    }

    fn check(&self, _request: &Request<'_>) -> Result<(), Refusal> {
        Ok(())
    }

    fn invocation(&self, request: &Request<'_>) -> Invocation {
        // `--allow-all` grants tools, paths and URLs; `--no-ask-user` removes
        // the one tool that would wait for a person.
        let mut args = vec![
            format!("--prompt={PROMPT_SLOT}"),
            "--output-format=json".to_owned(),
            "--allow-all".to_owned(),
            "--no-ask-user".to_owned(),
            "--no-color".to_owned(),
            "-C".to_owned(),
            request.cwd.display().to_string(),
        ];
        if let Some(model) = request.model {
            args.push(format!("--model={model}"));
        }
        if let Some(effort) = request.effort {
            args.push(format!("--effort={}", effort.as_str()));
        }
        if let Some(session) = request.session {
            args.push(format!("--resume={session}"));
        }
        Invocation {
            args,
            prompt_via: PromptVia::Argument(0),
            env_remove: Vec::new(),
        }
    }

    fn normaliser(&self) -> Box<dyn Normaliser> {
        Box::new(CopilotStream::default())
    }

    fn models(&self) -> Vec<String> {
        [
            "from GitHub's documentation of 2026-12; an account may offer fewer or more:",
            "claude-sonnet-5.5",
            "claude-opus-5.5",
            "claude-haiku-5.5",
            "claude-haiku-4.5",
            "gpt-5.4",
            "gpt-5.3-codex",
            "gpt-6.2-sol",
            "gpt-6.1-sol",
            "gpt-6.1-terra",
            "gpt-6.2-astra",
            "gpt-6-astra",
            "gpt-6-luna",
            "gemini-3.7-flash",
            "gemini-3.8-flash",
            "gemini-4-hydrogen",
            "auto",
        ]
        .map(str::to_owned)
        .to_vec()
    }
}

#[derive(Default)]
struct CopilotStream {
    started: HashSet<String>,
}

impl Normaliser for CopilotStream {
    fn read(&mut self, line: &Value, outcome: &mut Outcome) -> Vec<Event> {
        let data = line.get("data").unwrap_or(&Value::Null);
        match line.get("type").and_then(Value::as_str) {
            Some("session.start" | "session.resume") => {
                outcome.session_if_missing(string_at(data, "sessionId"));
                outcome.model = string_at(data, "selectedModel");
                Vec::new()
            }
            Some("session.model_change") => {
                outcome.model = string_at(data, "newModel").or(outcome.model.take());
                Vec::new()
            }
            Some("assistant.message") => {
                let text = string_at(data, "content").filter(|text| !text.is_empty());
                let Some(text) = text else {
                    return Vec::new();
                };
                outcome.final_message = Some(text.clone());
                vec![Event::Text { text }]
            }
            Some("tool.execution_start") => self.tool_call(data).into_iter().collect(),
            Some("tool.execution_complete") => self.tool_result(data),
            Some("session.error") => {
                outcome.failed = true;
                outcome.session_if_missing(string_at(data, "sessionId"));
                outcome.interruption = super::Interruption::reason(data).or(outcome.interruption);
                let message = string_at(data, "message")
                    .or_else(|| output_text(&data["error"]))
                    .unwrap_or_else(|| "copilot reported an error".to_owned());
                vec![Event::Error { message }]
            }
            // The last line has no `data`: its fields are at the top.
            Some("result") => {
                outcome.failed = line.get("exitCode").and_then(Value::as_i64) != Some(0);
                if outcome.failed {
                    outcome.session_if_missing(string_at(line, "sessionId"));
                    outcome.interruption =
                        super::Interruption::reason(line).or(outcome.interruption);
                } else {
                    outcome.session(string_at(line, "sessionId"));
                    outcome.interruption = None;
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }
}

impl CopilotStream {
    fn tool_call(&mut self, data: &Value) -> Option<Event> {
        let id = string_at(data, "toolCallId")?;
        if !self.started.insert(id.clone()) {
            return None;
        }
        Some(Event::ToolCall {
            id,
            name: string_at(data, "toolName").unwrap_or_default(),
            input: data.get("arguments").cloned().unwrap_or(Value::Null),
        })
    }

    fn tool_result(&mut self, data: &Value) -> Vec<Event> {
        let Some(id) = string_at(data, "toolCallId") else {
            return Vec::new();
        };
        let succeeded = data.get("success").and_then(Value::as_bool) == Some(true);
        let output = if succeeded {
            data.pointer("/result/content")
        } else {
            data.pointer("/error/message")
        };
        vec![Event::ToolResult {
            id,
            output: output.and_then(output_text),
            is_error: !succeeded,
        }]
    }
}
