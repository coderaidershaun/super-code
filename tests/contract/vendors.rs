//! Provides the contract of each vendor's command line and stream, to support one
//! command for five vendor CLIs so that a change in how a vendor is started, resumed
//! or read fails here with the vendor's name, before any agent meets it.

use std::fs;

use serde_json::{Value, json};

use crate::support::{Fake, events, only, types};

pub const PROMPT: &str = "Reply with the single word ok";

/// The events of a run of `args` on a fake that replays `fixture`, the fake
/// left for the steps that follow.
pub fn ran(binary: &str, fixture: &str, args: &[&str]) -> (Fake, Vec<Value>) {
    let fake = Fake::replaying(binary, fixture);
    let stream = fake.stdout_of(args);
    (fake, events(&stream))
}

/// The arguments the fake vendor got when `run --resume 1 second` followed
/// the run already made on `fake`.
pub fn resumed(fake: &Fake) -> Vec<String> {
    let stream = fake.stdout_of(&["run", "--resume", "1", "second"]);
    assert_eq!(
        only(&events(&stream), "started")["resumed_from"],
        1,
        "the resumed run names the run it resumes"
    );
    fake.args().expect("the vendor was started")
}

pub fn follows(args: &[String], flag: &str, value: &str) -> bool {
    args.windows(2)
        .any(|pair| pair[0] == flag && pair[1] == value)
}

#[test]
fn claude_and_codex_are_started_headless_and_their_streams_become_the_same_events() {
    // Claude: print mode, stream JSON, bypass, the prompt on stdin, and the
    // variable that outranks its effort flag taken away.
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    let printed = fake
        .super_code(&[
            "run",
            "--purpose",
            "ask-claude",
            "--model",
            "haiku",
            "--effort",
            "low",
            PROMPT,
        ])
        .env("CLAUDE_CODE_EFFORT_LEVEL", "max")
        .assert()
        .success();
    let claude = events(&String::from_utf8_lossy(&printed.get_output().stdout));
    assert_eq!(
        fake.args().expect("claude ran"),
        [
            "-p",
            "--output-format",
            "stream-json",
            "--verbose",
            "--dangerously-skip-permissions",
            "--model",
            "haiku",
            "--effort",
            "low",
        ],
        "claude's command line"
    );
    assert_eq!(fake.stdin(), PROMPT, "claude's prompt is on stdin");
    assert!(
        !fake.environment().contains("CLAUDE_CODE_EFFORT_LEVEL"),
        "claude loses the variable that outranks its effort flag"
    );
    assert_eq!(
        types(&claude),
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
        "claude's events"
    );
    assert_eq!(
        only(&claude, "session"),
        &json!({"type": "session", "session_id": "00000000-0000-4000-8000-000000000101",
                "model": "claude-haiku-5-5"}),
        "claude's session"
    );
    assert_eq!(
        (&claude[2]["name"], &claude[2]["input"]["file_path"]),
        (&json!("Write"), &json!("/work/hello.txt")),
        "claude's tool call"
    );
    assert_eq!(
        claude[3]["id"], claude[2]["id"],
        "a result is paired with its call"
    );
    assert_eq!(
        (&claude[5]["output"], &claude[5]["is_error"]),
        (&json!("hi"), &json!(false)),
        "claude's tool result"
    );
    let result = only(&claude, "result");
    assert_eq!(
        (
            &result["status"],
            &result["exit_code"],
            &result["final_message"],
            &result["session_id"]
        ),
        (
            &json!("completed"),
            &json!(0),
            &json!("done"),
            &json!("00000000-0000-4000-8000-000000000101")
        ),
        "claude's result"
    );
    assert!(
        result["cost_usd"].as_f64().expect("claude reports cost") > 0.0,
        "claude's cost"
    );
    assert!(
        result["usage"]["cache_read_tokens"]
            .as_u64()
            .expect("cache")
            > 0,
        "claude's cache"
    );
    assert!(result["duration_ms"].is_u64(), "claude's duration");
    let resume = resumed(&fake);
    assert!(
        follows(&resume, "--resume", "00000000-0000-4000-8000-000000000101")
            && follows(&resume, "--model", "haiku"),
        "claude resumes its session with the same model: {resume:?}"
    );
    // Claude reports the whole session's cost on each turn; the fake reports the
    // same total again, so the resumed turn itself cost nothing.
    let store = rusqlite::Connection::open(fake.path("store/runs.db")).expect("store");
    let costs: (f64, f64) = store
        .query_row(
            "SELECT (SELECT cost_usd FROM run WHERE id = 1), (SELECT cost_usd FROM run WHERE id = 2)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("the costs");
    assert_eq!(costs, (0.00428915, 0.0), "each run holds its own cost");
    let other = fake.refused(&["run", "--vendor", "codex", "--resume", "1", "x"], 1);
    assert!(
        other.contains("run 1 was made with claude"),
        "resume on another vendor: {other}"
    );
    let missing = fake.refused(&["run", "--resume", "99", "x"], 1);
    assert!(
        missing.contains("run 99 is not in"),
        "resume of no run: {missing}"
    );

    // Codex: exec, JSON, bypass, the effort as a config override and the
    // folder by -C; cached tokens are taken out of the input.
    let (fake, codex) = ran(
        "codex",
        "codex_tool.jsonl",
        &[
            "run",
            "--purpose",
            "ask-codex",
            "--model",
            "gpt-5.6-luna",
            "--effort",
            "xhigh",
            PROMPT,
        ],
    );
    let work = fake.work().display().to_string();
    assert_eq!(
        fake.args().expect("codex ran"),
        [
            "exec",
            "--json",
            "--dangerously-bypass-approvals-and-sandbox",
            "--skip-git-repo-check",
            "-c",
            "agents.enabled=false",
            "-m",
            "gpt-5.6-luna",
            "-c",
            "model_reasoning_effort=\"xhigh\"",
            "-C",
            work.as_str(),
            "-",
        ],
        "codex's command line"
    );
    assert_eq!(fake.stdin(), PROMPT, "codex's prompt is on stdin");
    assert_eq!(
        types(&codex),
        [
            "started",
            "session",
            "text",
            "tool_call",
            "tool_result",
            "text",
            "result"
        ],
        "codex's events"
    );
    assert_eq!(
        (&codex[3]["name"], &codex[3]["input"]["changes"][0]["path"]),
        (&json!("file_change"), &json!("/work/hello.txt")),
        "codex's tool call"
    );
    let result = only(&codex, "result");
    assert_eq!(
        (
            &result["final_message"],
            &result["session_id"],
            &result["cost_usd"]
        ),
        (
            &json!("done"),
            &json!("00000000-0000-4000-8000-000000000103"),
            &Value::Null
        ),
        "codex's result"
    );
    // The fixture says input 28047 of which 13824 cached.
    assert_eq!(
        result["usage"],
        json!({"input_tokens": 14223, "output_tokens": 100, "cache_read_tokens": 13824,
               "cache_write_tokens": 0, "reasoning_tokens": 14}),
        "codex's usage"
    );
    let resume = resumed(&fake);
    assert_eq!(
        &resume[..2],
        ["exec", "resume"],
        "codex resumes by its subcommand"
    );
    assert_eq!(
        &resume[resume.len() - 2..],
        ["00000000-0000-4000-8000-000000000103", "-"],
        "codex resumes its thread"
    );
    assert!(
        !resume.contains(&"-C".to_owned()),
        "a resumed codex keeps its folder"
    );

    // Codex in another folder, with a shell command that fails, and the raw lines.
    let fake = Fake::replaying("codex", "codex_shell.jsonl");
    fake.set("stderr", "Reading additional input from stdin...\n");
    let elsewhere = fake.path("elsewhere");
    fs::create_dir(&elsewhere).expect("create folder");
    let elsewhere = fs::canonicalize(elsewhere).expect("canonical folder");
    let shell = events(&fake.stdout_of(&[
        "run",
        "--purpose",
        "ask-codex",
        "--cwd",
        elsewhere.to_str().expect("utf8 path"),
        PROMPT,
    ]));
    assert!(
        fake.args()
            .expect("codex ran")
            .contains(&elsewhere.display().to_string())
            && fake
                .environment()
                .contains(&format!("PWD={}", elsewhere.display())),
        "the vendor works in the folder given"
    );
    let call = only(&shell, "tool_call");
    assert_eq!(
        call["name"], "command_execution",
        "a shell command is a tool call"
    );
    assert!(
        call["input"]["command"]
            .as_str()
            .expect("command")
            .contains("cat hello.txt"),
        "the shell command: {call}"
    );
    let failed = only(&shell, "tool_result");
    assert_eq!(
        failed["is_error"], true,
        "a shell command that fails is an error"
    );
    assert!(
        failed["output"]
            .as_str()
            .expect("output")
            .starts_with("hi\n"),
        "its output"
    );
    let raw = events(&fake.stdout_of(&["show", "1", "--raw"]));
    assert_eq!(
        raw.len(),
        7,
        "the raw lines are six of stdout and one of stderr"
    );
    assert!(
        raw.iter().any(|line| line["stream"] == "stderr")
            && raw
                .iter()
                .find(|line| line["stream"] == "stdout")
                .is_some_and(|line| line["line"]
                    .as_str()
                    .is_some_and(|text| text.contains("thread.started"))),
        "the raw lines are the vendor's own: {raw:?}"
    );

    // The prompt comes from the argument, stdin or a file; an empty one starts nothing.
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.super_code(&["run", "--purpose", "ask-claude"])
        .write_stdin("a prompt\non two lines")
        .assert()
        .success();
    assert_eq!(
        fake.stdin(),
        "a prompt\non two lines",
        "the prompt from stdin"
    );
    let file = fake.path("prompt.md");
    fs::write(&file, "a prompt in a file").expect("write prompt");
    fake.stdout_of(&[
        "run",
        "--purpose",
        "ask-claude",
        "--prompt-file",
        file.to_str().expect("utf8"),
    ]);
    assert_eq!(fake.stdin(), "a prompt in a file", "the prompt from a file");
    let empty = Fake::replaying("claude", "claude_tool.jsonl");
    empty
        .super_code(&["run", "--purpose", "ask-claude"])
        .write_stdin("  \n")
        .assert()
        .failure();
    assert_eq!(empty.args(), None, "an empty prompt starts no vendor");
}
