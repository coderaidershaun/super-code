//! Provides the contract of the command lines and streams of Antigravity, Cursor and
//! Copilot, to support one command for five vendor CLIs so that a change in how one of
//! them is started, resumed or read fails here with the vendor's name.

use serde_json::{Value, json};

use super::vendors::{PROMPT, follows, ran, resumed};
use crate::support::{only, types};

#[test]
fn agy_cursor_and_copilot_are_started_headless_and_their_streams_become_the_same_events() {
    // Antigravity: the prompt attached to --print, the effort beside a base
    // model, the text pieces joined and the tool steps paired.
    let (fake, agy) = ran(
        "agy",
        "agy_tool.jsonl",
        &[
            "run",
            "--purpose",
            "ask-agy",
            "--model",
            "gemini-4-hydrogen",
            "--effort",
            "high",
            PROMPT,
        ],
    );
    assert_eq!(
        fake.args().expect("agy ran"),
        [
            "--print=Reply with the single word ok",
            "--output-format",
            "stream-json",
            "--dangerously-skip-permissions",
            "--model",
            "gemini-4-hydrogen",
            "--effort",
            "high",
        ],
        "agy's command line"
    );
    assert_eq!(fake.stdin(), "", "agy's prompt is not on stdin");
    let started = only(&agy, "started");
    assert_eq!(
        (
            &started["run"],
            &started["vendor"],
            &started["cwd"],
            &started["command"][0],
            &started["command"][1]
        ),
        (
            &json!(1),
            &json!("agy"),
            &json!(fake.work().display().to_string()),
            &json!("agy"),
            &json!("--print=<prompt>")
        ),
        "the started event holds the command without the prompt"
    );
    assert_eq!(
        types(&agy),
        [
            "started",
            "session",
            "tool_call",
            "tool_result",
            "tool_call",
            "tool_result",
            "text",
            "result"
        ],
        "agy's events"
    );
    assert_eq!(
        only(&agy, "session")["model"],
        "gemini-4-hydrogen",
        "agy's session"
    );
    assert_eq!(
        (&agy[2]["name"], &agy[4]["input"]["CommandLine"]),
        (&json!("write_file"), &json!("ls /nonexistent-dir-xyz")),
        "agy's tool calls"
    );
    assert!(
        agy[5]["output"]
            .as_str()
            .expect("output")
            .contains("exited with code 1"),
        "agy's failed step"
    );
    let result = only(&agy, "result");
    assert_eq!(
        (
            &only(&agy, "text")["text"],
            &result["final_message"],
            &result["usage"]["reasoning_tokens"],
            &result["usage"]["cache_write_tokens"]
        ),
        (&json!("done"), &json!("done"), &json!(108), &Value::Null),
        "agy's result"
    );
    assert!(
        follows(
            &resumed(&fake),
            "--conversation",
            "00000000-0000-4000-8000-000000000106"
        ),
        "agy resumes its conversation"
    );
    let (fake, _) = ran(
        "agy",
        "agy_tool.jsonl",
        &[
            "run",
            "--purpose",
            "ask-agy",
            "--model",
            "gemini-4-hydrogen-low",
            "--effort",
            "low",
            PROMPT,
        ],
    );
    let args = fake.args().expect("agy ran");
    assert!(
        args.contains(&"gemini-4-hydrogen-low".to_owned())
            && !args.contains(&"--effort".to_owned()),
        "agy gets no effort flag when the model id states it: {args:?}"
    );

    // Cursor: force, trust and workspace, the effort in the model id; tools
    // named by their key, and a result without success marked.
    let (fake, cursor) = ran(
        "cursor-agent",
        "cursor_tool.jsonl",
        &[
            "run",
            "--purpose",
            "ask-cursor",
            "--model",
            "gpt-5.4-high",
            "--effort",
            "high",
            PROMPT,
        ],
    );
    let work = fake.work().display().to_string();
    assert_eq!(
        fake.args().expect("cursor ran"),
        [
            "-p",
            "--output-format",
            "stream-json",
            "--force",
            "--trust",
            "--approve-mcps",
            "--sandbox",
            "disabled",
            "--workspace",
            work.as_str(),
            "--model",
            "gpt-5.4-high",
            "--",
            PROMPT,
        ],
        "cursor's command line"
    );
    assert_eq!(
        types(&cursor),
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
        ],
        "cursor's events"
    );
    assert_eq!(
        (
            &cursor[3]["name"],
            &cursor[3]["input"],
            &cursor[4]["is_error"],
            &cursor[5]["name"],
            &cursor[6]["is_error"]
        ),
        (
            &json!("readToolCall"),
            &json!({"path": "README.md"}),
            &json!(false),
            &json!("mcp_lookup"),
            &json!(true)
        ),
        "cursor's tools"
    );
    let result = only(&cursor, "result");
    assert_eq!(
        (
            &result["model"],
            &result["usage"]["input_tokens"],
            &result["usage"]["cache_write_tokens"]
        ),
        (&json!("GPT-5.4 High"), &json!(7), &json!(39331)),
        "cursor's result"
    );
    assert!(
        follows(
            &resumed(&fake),
            "--resume",
            "00000000-0000-4000-8000-000000000107"
        ),
        "cursor resumes its chat"
    );

    // Copilot: the prompt as an option, JSON, allow-all and its effort flag;
    // text from whole messages, tools from execution events.
    let (fake, copilot) = ran(
        "copilot",
        "copilot_tool.jsonl",
        &[
            "run",
            "--purpose",
            "ask-copilot",
            "--model",
            "claude-haiku-5.5",
            "--effort",
            "max",
            PROMPT,
        ],
    );
    let work = fake.work().display().to_string();
    assert_eq!(
        fake.args().expect("copilot ran"),
        [
            "--prompt=Reply with the single word ok",
            "--output-format=json",
            "--allow-all",
            "--no-ask-user",
            "--no-color",
            "-C",
            work.as_str(),
            "--model=claude-haiku-5.5",
            "--effort=max",
        ],
        "copilot's command line"
    );
    assert_eq!(
        types(&copilot),
        [
            "started",
            "session",
            "tool_call",
            "tool_result",
            "tool_call",
            "tool_result",
            "text",
            "result"
        ],
        "copilot's events"
    );
    assert_eq!(
        (
            &copilot[2]["name"],
            &copilot[3]["output"],
            &copilot[5]["is_error"]
        ),
        (&json!("bash"), &json!("seed"), &json!(true)),
        "copilot's tools"
    );
    let result = only(&copilot, "result");
    assert_eq!(
        (
            &result["final_message"],
            &result["session_id"],
            &result["model"],
            &result["usage"]["input_tokens"]
        ),
        (
            &json!("DONE"),
            &json!("00000000-0000-4000-8000-000000000109"),
            &json!("claude-haiku-5.5"),
            &Value::Null
        ),
        "copilot's result"
    );
    assert!(
        resumed(&fake).contains(&"--resume=00000000-0000-4000-8000-000000000109".to_owned()),
        "copilot resumes its session"
    );
}
