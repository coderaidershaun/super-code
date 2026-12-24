//! Provides everything `super-code` knows about Claude Code's headless CLI, to
//! support vendor-agnostic runs so that a change in `claude` is fixed in one file.

use serde_json::Value;

use super::Interruption;
use super::event::{Event, Normaliser, Outcome, Usage, count_at, output_text, string_at};
use super::{Effort, Facts, Harness, Invocation, PromptVia, Refusal, Request, Vendor, VendorName};

pub(super) struct Claude;

static FACTS: Facts = Facts {
    title: "Claude Code",
    binary: "claude",
    proof: "real-run",
    effort: "--effort <level>. Claude Code lowers a level the model lacks, and ignores an \
             unknown one, without failing, so super-code refuses any model whose levels it \
             does not know",
    models: "an alias (fable, opus, sonnet, haiku) or a full id such as claude-haiku-5-5",
    constrains_answer: true,
    refused_schema_keywords: &[],
    example_model: "haiku",
    example_effort: Effort::Low,
    harness: Some(Harness {
        marker: "CLAUDECODE",
        effort_variable: Some("CLAUDE_EFFORT"),
        attended_variable: Some("CLAUDE_CODE_SESSION_ATTENDED"),
        entry_path: ".claude/commands/super-code.md",
        entry_text: concat!(
            include_str!("entry/claude.md"),
            "\n",
            include_str!("entry/steps.md")
        ),
        master_path: ".claude/commands/super-master.md",
        master_text: concat!(
            include_str!("entry/claude-master.md"),
            "\n",
            include_str!("entry/master-steps.md")
        ),
    }),
    subagent_tools: &["Agent", "Task"],
    subagent_switch: "--disallowedTools Agent,Task (Agent in current builds, Task in older ones)",
    // Seen on a real run: three turns of one session, each resumed, each gave a
    // total_cost_usd equal to the sum of its turn's and every earlier turn's.
    cost_is_session_total: true,
};

const ALIASES: [&str; 6] = ["fable", "opus", "sonnet", "haiku", "best", "opusplan"];
const WITHOUT_XHIGH: [Effort; 4] = [Effort::Low, Effort::Medium, Effort::High, Effort::Max];

/// The effort levels Claude Code documents for `model`, or `None` for a model
/// the table does not hold.
fn effort_levels(model: &str) -> Option<&'static [Effort]> {
    let name = model.trim_end_matches("[1m]").to_ascii_lowercase();
    let every_level = ALIASES.contains(&name.as_str())
        || name.contains("fable")
        || ["claude-opus-5", "claude-sonnet-5", "claude-haiku-5"]
            .iter()
            .any(|family| name.starts_with(family))
        || name.starts_with("claude-opus-4-8")
        || name.starts_with("claude-opus-4-7");
    if every_level {
        return Some(&Effort::ALL);
    }
    let lacks_xhigh = name.starts_with("claude-opus-4-6") || name.starts_with("claude-sonnet-4-6");
    lacks_xhigh.then_some(&WITHOUT_XHIGH)
}

fn refusal(problem: String, accepts: String) -> Refusal {
    Refusal {
        vendor: "claude",
        problem,
        accepts,
    }
}

const KNOWN_MODELS: &str = "the aliases fable, opus, sonnet and haiku, and ids of the \
                            claude-fable, claude-opus-5, claude-sonnet-5, claude-haiku-5, \
                            claude-opus-4-8, claude-opus-4-7, claude-opus-4-6 and \
                            claude-sonnet-4-6 families";

impl Vendor for Claude {
    fn name(&self) -> VendorName {
        VendorName::Claude
    }

    fn facts(&self) -> &'static Facts {
        &FACTS
    }

    fn interactive_session_id(&self) -> Option<String> {
        std::env::var("CLAUDE_CODE_SESSION_ID").ok()
    }

    fn check(&self, request: &Request<'_>) -> Result<(), Refusal> {
        let Some(effort) = request.effort else {
            return Ok(());
        };
        let Some(model) = request.model else {
            return Err(refusal(
                format!(
                    "effort {} without a model, because the levels depend on the model",
                    effort.as_str()
                ),
                format!("an effort together with --model: {KNOWN_MODELS}"),
            ));
        };
        match effort_levels(model) {
            Some(levels) if levels.contains(&effort) => Ok(()),
            Some(levels) => Err(refusal(
                format!("model {model} at effort {}", effort.as_str()),
                format!("{} for that model", Effort::list(levels)),
            )),
            None => Err(refusal(
                format!(
                    "model {model} at a stated effort, because super-code does not know \
                     that model's levels"
                ),
                KNOWN_MODELS.to_owned(),
            )),
        }
    }

    fn invocation(&self, request: &Request<'_>) -> Invocation {
        // `--verbose` is required by `claude` for stream-json in print mode.
        let mut args: Vec<String> = [
            "-p",
            "--output-format",
            "stream-json",
            "--verbose",
            "--dangerously-skip-permissions",
        ]
        .map(str::to_owned)
        .to_vec();
        if let Some(model) = request.model {
            args.extend(["--model".to_owned(), model.to_owned()]);
        }
        if let Some(effort) = request.effort {
            args.extend(["--effort".to_owned(), effort.as_str().to_owned()]);
        }
        if let Some(session) = request.session {
            args.extend(["--resume".to_owned(), session.to_owned()]);
        }
        if request.no_subagents {
            // One value, so that the list cannot take the next option as a tool.
            args.extend(["--disallowedTools".to_owned(), "Agent,Task".to_owned()]);
        }
        if let Some(schema) = request.answer_schema {
            // `--tools ""` leaves the agent no built-in tool, and
            // `--strict-mcp-config` with no MCP config leaves it no other.
            let only_answer = [
                "--json-schema",
                schema.text,
                "--tools",
                "",
                "--strict-mcp-config",
            ];
            args.extend(only_answer.map(str::to_owned));
        }
        // The variable outranks `--effort`, so it would change a stated effort.
        let env_remove = match request.effort {
            Some(_) => vec!["CLAUDE_CODE_EFFORT_LEVEL"],
            None => Vec::new(),
        };
        Invocation {
            args,
            prompt_via: PromptVia::Stdin,
            env_remove,
        }
    }

    fn normaliser(&self) -> Box<dyn Normaliser> {
        Box::new(ClaudeStream::default())
    }

    fn models(&self) -> Vec<String> {
        [
            "fable efforts=low,medium,high,xhigh,max",
            "opus efforts=low,medium,high,xhigh,max",
            "sonnet efforts=low,medium,high,xhigh,max",
            "haiku efforts=low,medium,high,xhigh,max",
            "claude-fable-5-2 efforts=low,medium,high,xhigh,max",
            "claude-opus-5-5 efforts=low,medium,high,xhigh,max",
            "claude-sonnet-5-5 efforts=low,medium,high,xhigh,max",
            "claude-haiku-5-5 efforts=low,medium,high,xhigh,max",
        ]
        .map(str::to_owned)
        .to_vec()
    }
}

/// Claude reports the usage of each model call on each of its assistant
/// messages; a call whose content comes in several messages repeats the same
/// message id, with the count as it stood then. The last count of each call
/// is kept, and the run's tally is their sum.
#[derive(Default)]
struct ClaudeStream {
    calls: Vec<(String, Usage)>,
}

impl ClaudeStream {
    fn note_call(&mut self, line: &Value, outcome: &mut Outcome) {
        let message = line.get("message");
        let id = message.and_then(|message| string_at(message, "id"));
        let usage = message.and_then(|message| message.get("usage"));
        let (Some(id), Some(usage)) = (id, usage) else {
            return;
        };
        let usage = usage_of(usage);
        match self.calls.iter_mut().find(|(seen, _)| *seen == id) {
            Some((_, kept)) => *kept = usage.filling_gaps_from(kept),
            None => self.calls.push((id, usage)),
        }
        let tally = self
            .calls
            .iter()
            .fold(Usage::default(), |sum, (_, usage)| sum.plus(usage));
        outcome.turns = Some(tally);
    }
}

impl Normaliser for ClaudeStream {
    fn is_child(&self, line: &Value, outcome: &Outcome) -> bool {
        !line["parent_tool_use_id"].is_null()
            || (line["type"] == "assistant" && line["agent_id"].is_string())
            || outcome.is_native(&line["session_id"])
    }

    fn read(&mut self, line: &Value, outcome: &mut Outcome) -> Vec<Event> {
        // A message of one of Claude's own sub-agents counts as well: its
        // calls are spent by this run.
        if line["type"] == "assistant" {
            self.note_call(line, outcome);
        }
        if self.is_child(line, outcome) {
            outcome.native_session(&line["session_id"]);
            return message_events(line);
        }
        let kind = line["type"].as_str();
        if matches!(
            kind,
            Some("assistant" | "user" | "error" | "rate_limit_event")
        ) {
            outcome.session_if_missing(string_at(line, "session_id"));
        }
        // A limited CLI may exit before the final result event.
        if line["type"] == "assistant" {
            let error = &line["error"];
            outcome.interruption = Interruption::reason(error)
                .or_else(|| Interruption::reason(&line["message"]["stop_reason"]))
                .or(outcome.interruption);
            if line["aborted"] == true {
                outcome.interruption = outcome.interruption.or(Some(Interruption::Interrupted));
                outcome.failed = true;
            } else if !error.is_null() && error != false {
                outcome.failed = true;
            }
        }
        match kind {
            Some("system") if line.get("subtype").and_then(Value::as_str) == Some("init") => {
                outcome.session_if_missing(string_at(line, "session_id"));
                outcome.model = string_at(line, "model");
                Vec::new()
            }
            Some("rate_limit_event") if line["rate_limit_info"]["status"] == "rejected" => {
                outcome.interruption = Some(Interruption::Capacity);
                Vec::new()
            }
            Some("error") => {
                outcome.failed = true;
                let error = &line["error"];
                outcome.interruption = Interruption::reason(line).or(outcome.interruption);
                let message = string_at(line, "message")
                    .or_else(|| string_at(error, "message"))
                    .or_else(|| output_text(error))
                    .unwrap_or_else(|| "claude reported an error".to_owned());
                vec![Event::Error { message }]
            }
            Some("assistant" | "user") => message_events(line),
            Some("result") => result_events(line, outcome),
            _ => Vec::new(),
        }
    }
}

/// The text, tool calls and tool results in one message's content blocks.
fn message_events(line: &Value) -> Vec<Event> {
    let blocks = line
        .pointer("/message/content")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    blocks.iter().filter_map(block_event).collect()
}

fn block_event(block: &Value) -> Option<Event> {
    match block.get("type").and_then(Value::as_str)? {
        "text" => Some(Event::Text {
            text: string_at(block, "text")?,
        }),
        "tool_use" => Some(Event::ToolCall {
            id: string_at(block, "id")?,
            name: string_at(block, "name")?,
            input: block.get("input").cloned().unwrap_or(Value::Null),
        }),
        "tool_result" => Some(Event::ToolResult {
            id: string_at(block, "tool_use_id")?,
            output: block.get("content").and_then(tool_output),
            is_error: block.get("is_error").and_then(Value::as_bool) == Some(true),
        }),
        _ => None,
    }
}

/// A tool result is a string, or a list of blocks whose text parts are joined.
fn tool_output(content: &Value) -> Option<String> {
    let Some(blocks) = content.as_array() else {
        return output_text(content);
    };
    let texts: Vec<String> = blocks
        .iter()
        .filter_map(|block| string_at(block, "text"))
        .collect();
    if texts.is_empty() {
        return output_text(content);
    }
    Some(texts.join("\n"))
}

/// One usage object of Claude, on a message or on the result, in the common meaning.
fn usage_of(usage: &Value) -> Usage {
    Usage {
        input_tokens: count_at(usage, "input_tokens"),
        output_tokens: count_at(usage, "output_tokens"),
        cache_read_tokens: count_at(usage, "cache_read_input_tokens"),
        cache_write_tokens: count_at(usage, "cache_creation_input_tokens"),
        reasoning_tokens: usage
            .pointer("/output_tokens_details/thinking_tokens")
            .and_then(Value::as_u64),
    }
}

/// One model's entry of a result's `modelUsage`, in the common meaning.
fn model_usage_of(usage: &Value) -> Usage {
    Usage {
        input_tokens: count_at(usage, "inputTokens"),
        output_tokens: count_at(usage, "outputTokens"),
        cache_read_tokens: count_at(usage, "cacheReadInputTokens"),
        cache_write_tokens: count_at(usage, "cacheCreationInputTokens"),
        reasoning_tokens: count_at(usage, "thinkingTokens"),
    }
}

fn result_events(line: &Value, outcome: &mut Outcome) -> Vec<Event> {
    if let Some(result) = string_at(line, "result").filter(|text| !text.is_empty()) {
        outcome.final_message = Some(result);
    }
    outcome.cost_usd = line
        .get("total_cost_usd")
        .and_then(Value::as_f64)
        .or(outcome.cost_usd);
    // `modelUsage` counts the whole process, model by model; `usage` counts
    // only the turns since the last result, and a process that goes on after
    // a result (to read a background task, say) writes a second one.
    if let Some(models) = line.get("modelUsage").and_then(Value::as_object)
        && !models.is_empty()
    {
        outcome.usage = models
            .values()
            .map(model_usage_of)
            .fold(Usage::default(), |sum, usage| sum.plus(&usage));
    } else if let Some(usage) = line.get("usage") {
        outcome.usage = outcome.usage.plus(&usage_of(usage));
    }
    let subtype = line["subtype"].as_str().unwrap_or_default();
    outcome.failed = line["is_error"] == true || subtype.starts_with("error");
    let terminal = match line["terminal_reason"].as_str() {
        Some("blocking_limit" | "rapid_refill_breaker") => Some(Interruption::Context),
        Some("aborted_streaming" | "aborted_tools") => Some(Interruption::Interrupted),
        _ => ["stop_reason", "subtype", "terminal_reason", "error"]
            .iter()
            .find_map(|key| Interruption::reason(&line[*key])),
    };
    if !outcome.failed {
        outcome.session(string_at(line, "session_id"));
        outcome.interruption = terminal;
        return Vec::new();
    }
    outcome.session_if_missing(string_at(line, "session_id"));
    outcome.interruption = terminal
        .or_else(|| Interruption::reason(line))
        .or_else(|| Interruption::reason(&line["startup_failure_reason"]))
        .or_else(|| Interruption::reason(&line["result"]))
        .or(outcome.interruption);
    let errors: Vec<&str> = line
        .get("errors")
        .and_then(Value::as_array)
        .map(|errors| errors.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let message = if errors.is_empty() {
        outcome.final_message.clone().unwrap_or_else(|| {
            let subtype = string_at(line, "subtype").unwrap_or_default();
            format!("claude ended with an error: {subtype}")
        })
    } else {
        errors.join("; ")
    };
    vec![Event::Error { message }]
}
