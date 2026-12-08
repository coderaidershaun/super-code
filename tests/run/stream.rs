//! Tests that each vendor's recorded stream comes out as the same event shapes,
//! with the session, usage, cost and final message in the result event.

use serde_json::{Value, json};

use crate::support::{Fake, events, only, types};

/// Runs `vendor` against the fixture and returns the printed events.
fn normalised(binary: &str, vendor: &str, fixture: &str) -> Vec<Value> {
    let fake = Fake::replaying(binary, fixture);
    events(&fake.stdout_of(&["run", "--purpose", &format!("ask-{vendor}"), "the prompt"]))
}

#[test]
fn claude_stream_becomes_tool_calls_results_text_and_a_costed_result() {
    let events = normalised("claude", "claude", "claude_tool.jsonl");

    assert_eq!(
        types(&events),
        [
            "started",
            "session",
            "tool_call",
            "tool_result",
            "tool_call",
            "tool_result",
            "text",
            "result"
        ]
    );
    assert_eq!(
        only(&events, "session"),
        &json!({"type": "session", "session_id": "00000000-0000-4000-8000-000000000101",
                "model": "claude-haiku-5-5"})
    );
    assert_eq!(events[2]["name"], "Write");
    assert_eq!(events[2]["input"]["file_path"], "/work/hello.txt");
    assert_eq!(events[3]["id"], events[2]["id"]);
    assert_eq!(events[5]["output"], "hi");
    assert_eq!(events[5]["is_error"], false);
    assert_eq!(only(&events, "text")["text"], "done");

    let result = only(&events, "result");
    assert_eq!(result["status"], "completed");
    assert_eq!(result["exit_code"], 0);
    assert_eq!(result["final_message"], "done");
    assert_eq!(result["session_id"], "00000000-0000-4000-8000-000000000101");
    assert!(result["cost_usd"].as_f64().expect("claude reports cost") > 0.0);
    assert!(
        result["usage"]["cache_read_tokens"]
            .as_u64()
            .expect("cache tokens")
            > 0
    );
    assert!(result["duration_ms"].is_u64());
}

#[test]
fn codex_stream_becomes_the_same_shapes_with_cached_tokens_taken_out_of_input() {
    let events = normalised("codex", "codex", "codex_tool.jsonl");

    assert_eq!(
        types(&events),
        [
            "started",
            "session",
            "text",
            "tool_call",
            "tool_result",
            "text",
            "result"
        ]
    );
    assert_eq!(events[3]["name"], "file_change");
    assert_eq!(events[3]["input"]["changes"][0]["path"], "/work/hello.txt");
    let result = only(&events, "result");
    assert_eq!(result["final_message"], "done");
    assert_eq!(result["session_id"], "00000000-0000-4000-8000-000000000103");
    // The fixture says input 28047 of which 13824 cached.
    assert_eq!(
        result["usage"],
        json!({"input_tokens": 14223, "output_tokens": 100, "cache_read_tokens": 13824,
               "cache_write_tokens": 0, "reasoning_tokens": 14})
    );
    assert_eq!(result["cost_usd"], Value::Null);
}

#[test]
fn codex_shell_command_that_fails_is_a_tool_result_with_is_error() {
    let events = normalised("codex", "codex", "codex_shell.jsonl");

    let call = only(&events, "tool_call");
    assert_eq!(call["name"], "command_execution");
    assert!(
        call["input"]["command"]
            .as_str()
            .expect("command")
            .contains("cat hello.txt")
    );
    let result = only(&events, "tool_result");
    assert_eq!(result["is_error"], true);
    assert!(
        result["output"]
            .as_str()
            .expect("output")
            .starts_with("hi\n")
    );
}

#[test]
fn agy_stream_joins_text_pieces_and_pairs_tool_steps() {
    let events = normalised("agy", "agy", "agy_tool.jsonl");

    assert_eq!(
        types(&events),
        [
            "started",
            "session",
            "tool_call",
            "tool_result",
            "tool_call",
            "tool_result",
            "text",
            "result"
        ]
    );
    assert_eq!(only(&events, "session")["model"], "gemini-4-hydrogen");
    assert_eq!(events[2]["name"], "write_file");
    assert_eq!(events[4]["input"]["CommandLine"], "ls /nonexistent-dir-xyz");
    assert!(
        events[5]["output"]
            .as_str()
            .expect("output")
            .contains("exited with code 1")
    );
    assert_eq!(only(&events, "text")["text"], "done");
    let result = only(&events, "result");
    assert_eq!(result["final_message"], "done");
    assert_eq!(result["usage"]["reasoning_tokens"], 108);
    assert_eq!(result["usage"]["cache_write_tokens"], Value::Null);
}

#[test]
fn cursor_stream_names_tools_by_their_key_and_marks_a_result_without_success() {
    let events = normalised("cursor-agent", "cursor", "cursor_tool.jsonl");

    assert_eq!(
        types(&events),
        [
            "started",
            "session",
            "text",
            "tool_call",
            "tool_result",
            "tool_call",
            "tool_result",
            "text",
            "result"
        ]
    );
    assert_eq!(events[3]["name"], "readToolCall");
    assert_eq!(events[3]["input"], json!({"path": "README.md"}));
    assert_eq!(events[4]["is_error"], false);
    assert_eq!(events[5]["name"], "mcp_lookup");
    assert_eq!(events[6]["is_error"], true);
    let result = only(&events, "result");
    assert_eq!(result["model"], "GPT-5.4 High");
    assert_eq!(result["usage"]["input_tokens"], 7);
    assert_eq!(result["usage"]["cache_write_tokens"], 39331);
}

#[test]
fn copilot_stream_takes_text_from_whole_messages_and_tools_from_execution_events() {
    let events = normalised("copilot", "copilot", "copilot_tool.jsonl");

    assert_eq!(
        types(&events),
        [
            "started",
            "session",
            "tool_call",
            "tool_result",
            "tool_call",
            "tool_result",
            "text",
            "result"
        ]
    );
    assert_eq!(events[2]["name"], "bash");
    assert_eq!(events[3]["output"], "seed");
    assert_eq!(events[5]["is_error"], true);
    let result = only(&events, "result");
    assert_eq!(result["final_message"], "DONE");
    assert_eq!(result["session_id"], "00000000-0000-4000-8000-000000000109");
    assert_eq!(result["model"], "claude-haiku-5.5");
    assert_eq!(result["usage"]["input_tokens"], Value::Null);
}

/// Replays a stream in which the vendor reports a failure, with the exit
/// status the real vendor ended with, and returns the printed events.
fn failed_run(binary: &str, vendor: &str, fixture: &str) -> Vec<Value> {
    let fake = Fake::replaying(binary, fixture);
    fake.set("exit", "1");
    let assert = fake
        .super_code(&[
            "run",
            "--purpose",
            &format!("ask-{vendor}"),
            "--model",
            "no-such-model",
            "--allow-inexact",
            "x",
        ])
        .assert()
        .failure()
        .code(1);
    let output = assert.get_output();
    let error = String::from_utf8(output.stderr.clone()).expect("utf8 stderr");
    assert!(error.contains("run 1 ended as failed"), "{error}");
    events(&String::from_utf8(output.stdout.clone()).expect("utf8 stdout"))
}

#[test]
fn a_model_the_vendor_rejects_ends_as_failed_with_the_vendors_own_message() {
    let claude = failed_run("claude", "claude", "claude_bad_model.jsonl");
    let message = only(&claude, "error")["message"].as_str().expect("message");
    assert!(
        message.contains("issue with the selected model (no-such-model)"),
        "{message}"
    );
    assert_eq!(only(&claude, "result")["status"], "failed");

    let codex = failed_run("codex", "codex", "codex_bad_model.jsonl");
    let errors: Vec<&Value> = codex
        .iter()
        .filter(|event| event["type"] == "error")
        .collect();
    assert_eq!(
        errors.len(),
        2,
        "the warning, and the failure once though Codex says it twice"
    );
    assert!(
        errors[1]["message"]
            .as_str()
            .expect("message")
            .contains("is not supported")
    );

    let agy = failed_run("agy", "agy", "agy_bad_effort.jsonl");
    let message = only(&agy, "error")["message"].as_str().expect("message");
    assert!(message.contains("has no \"max\" effort (available: low, medium, high, xhigh)"));

    let copilot = failed_run("copilot", "copilot", "copilot_bad_model.jsonl");
    let message = only(&copilot, "error")["message"]
        .as_str()
        .expect("message");
    assert!(
        message.contains("\"no-such-model\" is not available"),
        "{message}"
    );
}

#[test]
fn a_vendor_that_exits_non_zero_without_saying_why_gets_an_error_from_its_stderr() {
    let fake = Fake::replaying("cursor-agent", "cursor_tool.jsonl");
    fake.set("stdout", "");
    fake.set(
        "stderr",
        "Error: Authentication required. Please run 'agent login' first\n",
    );
    fake.set("exit", "1");

    let assert = fake
        .super_code(&["run", "--purpose", "ask-cursor", "x"])
        .assert()
        .failure();

    let stream = String::from_utf8(assert.get_output().stdout.clone()).expect("utf8 stdout");
    let events = events(&stream);
    assert_eq!(types(&events), ["started", "error", "result"]);
    assert_eq!(
        events[1]["message"],
        "`cursor-agent` exited with status 1: Error: Authentication required. Please run \
         'agent login' first"
    );
    assert_eq!(events[2]["status"], "failed");
    assert_eq!(events[2]["exit_code"], 1);
}

#[test]
fn the_started_event_holds_the_command_without_the_prompt() {
    let fake = Fake::replaying("agy", "agy_tool.jsonl");

    let stream = fake.stdout_of(&[
        "run",
        "--purpose",
        "ask-agy",
        "a long prompt nobody wants twice",
    ]);

    let events = events(&stream);
    let started = only(&events, "started");
    assert_eq!(started["run"], 1);
    assert_eq!(started["vendor"], "agy");
    assert_eq!(started["cwd"], fake.work().display().to_string());
    assert_eq!(started["command"][0], "agy");
    assert_eq!(started["command"][1], "--print=<prompt>");
    assert!(!stream.contains("nobody wants twice"));
}

#[test]
fn raw_adds_each_vendor_line_to_the_stream() {
    let fake = Fake::replaying("codex", "codex_tool.jsonl");
    fake.set("stderr", "Reading additional input from stdin...\n");

    let stream = fake.stdout_of(&["run", "--purpose", "ask-codex", "--raw", "x"]);

    let events = events(&stream);
    let raw: Vec<&Value> = events
        .iter()
        .filter(|event| event["type"] == "raw")
        .collect();
    assert_eq!(raw.len(), 8, "seven stdout lines and one stderr line");
    assert!(raw.iter().any(|line| line["stream"] == "stderr"));
    let first_stdout = raw
        .iter()
        .find(|line| line["stream"] == "stdout")
        .expect("a stdout line");
    assert!(
        first_stdout["line"]
            .as_str()
            .expect("line")
            .contains("thread.started")
    );
}
