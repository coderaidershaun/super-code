//! Tests that `super-code decision` prints one JSON value that fits the schema
//! or fails, whichever vendor answers, and that each attempt is recorded.

use serde_json::{Value, json};

use crate::support::{Fake, stderr_of};

const SCHEMA: &str = r#"{"type":"object","properties":{"verdict":{"enum":["yes","no"]},"reason":{"type":"string"}},"required":["verdict","reason"],"additionalProperties":false}"#;
const GOOD: &str = r#"{"verdict":"yes","reason":"it is"}"#;
const BAD: &str = r#"{"verdict":"maybe","reason":"unsure"}"#;

/// A fake `binary` that answers every decision, with `system-1` given to `vendor`.
fn deciding(binary: &str, vendor: &str, model: &str) -> Fake {
    let fake = Fake::without_vendor();
    fake.install(binary);
    let config = format!("system-1: {{ vendor: {vendor}, model: {model}, effort: low }}\n");
    fake.write_config("default", &config);
    fake
}

/// The stream of an `agy` run whose last message is `answer`.
fn agy_stream(answer: &str) -> String {
    let id = "c0ffee00-0000-4000-8000-000000000001";
    let lines = [
        json!({"event":"init","conversation_id":id,"init":{"model":"gemini-4-hydrogen"}}),
        json!({"event":"step_update","step_update":{"conversation_id":id,"step_index":1,
            "state":"DONE","step_type":"agent_response","text_delta":answer}}),
        json!({"event":"result","result":{"conversation_id":id,"status":"SUCCESS",
            "response":answer,"num_turns":1}}),
    ];
    lines.map(|line| line.to_string() + "\n").concat()
}

pub fn claude_stream(answer: &str) -> String {
    let id = "00000000-0000-4000-8000-000000000101";
    let lines = [
        json!({"type":"system","subtype":"init","session_id":id,"model":"claude-haiku-5-5"}),
        json!({"type":"result","subtype":"success","is_error":false,"result":answer,
            "session_id":id,"structured_output":serde_json::from_str::<Value>(answer).ok()}),
    ];
    lines.map(|line| line.to_string() + "\n").concat()
}

fn codex_stream(answer: &str) -> String {
    let lines = [
        json!({"type":"thread.started","thread_id":"00000000-0000-4000-8000-000000000105"}),
        json!({"type":"turn.started"}),
        json!({"type":"item.completed","item":{"id":"item_0","type":"agent_message","text":answer}}),
        json!({"type":"turn.completed","usage":{"input_tokens":10,"output_tokens":5}}),
    ];
    lines.map(|line| line.to_string() + "\n").concat()
}

#[test]
fn a_fitting_answer_is_the_only_line_on_stdout_and_the_run_is_recorded() {
    let fake = deciding("claude", "claude", "haiku");
    fake.set("stdout", &claude_stream(GOOD));

    let assert = fake
        .super_code(&["decision", "--prompt", "Is 17 prime?", "--format", SCHEMA])
        .assert()
        .success();

    let output = assert.get_output();
    assert_eq!(String::from_utf8_lossy(&output.stdout), format!("{GOOD}\n"));
    assert_eq!(stderr_of(output), "");
    assert_eq!(fake.calls(), 1);
    let runs = crate::support::listed_runs(&fake);
    assert!(
        runs.starts_with("purpose=system-1 label=- run=1 status=completed"),
        "{runs}"
    );
}

#[test]
fn claude_gets_the_schema_by_its_own_option_and_no_tools() {
    let fake = deciding("claude", "claude", "haiku");
    fake.set("stdout", &claude_stream(GOOD));

    fake.stdout_of(&["decision", "--prompt", "Is 17 prime?", "--format", SCHEMA]);

    let args = fake.args().expect("the vendor was started");
    let tail = &args[args.len() - 5..];
    assert_eq!(
        tail,
        [
            "--json-schema",
            SCHEMA,
            "--tools",
            "",
            "--strict-mcp-config"
        ]
    );
    // The vendor's option holds the schema, so the prompt is the text alone.
    assert_eq!(fake.stdin(), "Is 17 prime?");
}

#[test]
fn the_agent_works_in_an_empty_temporary_directory_that_is_removed() {
    let fake = deciding("claude", "claude", "haiku");
    fake.set("stdout", &claude_stream(GOOD));

    fake.stdout_of(&["decision", "--prompt", "Is 17 prime?", "--format", SCHEMA]);

    let directory = fake.vendor_directory();
    assert!(
        !directory.starts_with(fake.work()),
        "{}",
        directory.display()
    );
    assert!(!directory.exists());
}

#[test]
fn codex_gets_the_schema_as_a_file_and_a_shell_that_only_reads() {
    let fake = deciding("codex", "codex", "gpt-5.6-luna");
    fake.set("stdout", &codex_stream(GOOD));

    let stdout = fake.stdout_of(&["decision", "--prompt", "Is 17 prime?", "--format", SCHEMA]);

    assert_eq!(stdout, format!("{GOOD}\n"));
    let args = fake.args().expect("the vendor was started");
    assert!(!args.contains(&"--dangerously-bypass-approvals-and-sandbox".to_owned()));
    assert!(args.contains(&"sandbox_mode=\"read-only\"".to_owned()));
    let schema_file = args.iter().position(|arg| arg == "--output-schema");
    assert!(args[schema_file.expect("the option") + 1].ends_with("/schema.json"));
}

#[test]
fn a_vendor_with_no_schema_option_gets_the_schema_in_the_prompt() {
    let fake = deciding("agy", "agy", "gemini-4-hydrogen");
    let fenced = format!("Here it is:\n```json\n{GOOD}\n```\n");
    fake.set("stdout", &agy_stream(&fenced));

    let text = "Is 17 prime?";
    let stdout = fake.stdout_of(&["decision", "--format", SCHEMA, "--prompt", text]);

    // The answer is found inside the sentence and the code fence around it.
    assert_eq!(stdout, format!("{GOOD}\n"));
    let args = fake.args().expect("the vendor was started").join("\n");
    assert!(args.contains(&format!(
        "--print=Is 17 prime?\n\nAnswer with one JSON value that fits this JSON Schema, and \
         nothing else: no prose, no code fence.\n{SCHEMA}\n"
    )));
    assert!(!args.contains("--json-schema"));
}

#[test]
fn an_answer_that_does_not_fit_is_sent_back_to_the_same_session() {
    let fake = deciding("agy", "agy", "gemini-4-hydrogen");
    fake.set("stdout-1", &agy_stream(BAD));
    fake.set("stdout-2", &agy_stream(GOOD));

    let stdout = fake.stdout_of(&["decision", "--prompt", "Is 17 prime?", "--format", SCHEMA]);

    assert_eq!(stdout, format!("{GOOD}\n"));
    assert_eq!(fake.calls(), 2);
    let (args, _) = fake.call(2);
    let session = args.iter().position(|arg| arg == "--conversation");
    assert_eq!(
        args[session.expect("the option") + 1],
        "c0ffee00-0000-4000-8000-000000000001"
    );
    assert_eq!(
        args[0],
        "--print=That answer does not fit the schema: at /verdict: \"maybe\" is not one of \
         \"yes\" or \"no\". Answer again with one JSON value that fits it, and nothing else."
    );
    // Each attempt is a run of its own, newest first.
    let runs = crate::support::listed_runs(&fake);
    let lines: Vec<&str> = runs.lines().collect();
    assert!(
        lines[0].starts_with("purpose=system-1 label=\"retry 1\" run=2 status=completed"),
        "{runs}"
    );
    assert!(
        lines[1].starts_with("purpose=system-1 label=- run=1 status=completed"),
        "{runs}"
    );
}

#[test]
fn no_fitting_answer_within_the_retries_fails_with_an_empty_stdout() {
    let fake = deciding("agy", "agy", "gemini-4-hydrogen");
    fake.set("stdout", &agy_stream("I think so."));

    let assert = fake
        .super_code(&[
            "decision",
            "--prompt",
            "Is 17 prime?",
            "--format",
            SCHEMA,
            "--retries",
            "1",
        ])
        .assert()
        .failure()
        .code(1);

    let output = assert.get_output();
    assert_eq!(output.stdout, b"");
    assert_eq!(
        stderr_of(output),
        "error: no decision: the answer holds no JSON value; `super-code show 2` gives the \
         record of the last attempt\n"
    );
    assert_eq!(fake.calls(), 2);
}

#[test]
fn a_format_that_is_no_schema_is_refused_before_the_vendor_starts() {
    let fake = deciding("claude", "claude", "haiku");
    fake.set("stdout", &claude_stream(GOOD));

    for (format, error) in [
        ("{\"type\":", "error: --format is not JSON: "),
        (
            "{\"type\":\"sentence\"}",
            "error: --format is not a usable JSON Schema: ",
        ),
    ] {
        let assert = fake
            .super_code(&["decision", "--prompt", "Is 17 prime?", "--format", format])
            .assert()
            .failure()
            .code(1);

        let output = assert.get_output();
        assert_eq!(output.stdout, b"");
        let stderr = stderr_of(output);
        assert!(stderr.starts_with(error), "{stderr}");
        assert_eq!(stderr.lines().count(), 1);
        assert_eq!(fake.args(), None, "the vendor must not start");
        assert_eq!(
            crate::support::listed_runs(&fake),
            "",
            "no run may be recorded"
        );
    }
}

#[test]
fn the_text_comes_from_stdin_and_the_schema_from_a_file() {
    let fake = deciding("claude", "claude", "haiku");
    fake.set("stdout", &claude_stream(GOOD));
    let schema_file = fake.path("schema.json");
    std::fs::write(&schema_file, SCHEMA).expect("write schema");

    let assert = fake
        .super_code(&[
            "decision",
            "--format-file",
            schema_file.to_str().expect("utf8 path"),
        ])
        .write_stdin("Is 17 prime?")
        .assert()
        .success();

    assert_eq!(assert.get_output().stdout, format!("{GOOD}\n").as_bytes());
    assert_eq!(fake.stdin(), "Is 17 prime?");
}

#[test]
fn a_vendor_run_that_fails_is_not_asked_again() {
    let fake = deciding("agy", "agy", "gemini-4-hydrogen");
    fake.set("stdout", "");
    fake.set("stderr", "not signed in\n");
    fake.set("exit", "3");

    let assert = fake
        .super_code(&["decision", "--prompt", "Is 17 prime?", "--format", SCHEMA])
        .assert()
        .failure()
        .code(1);

    let stderr = stderr_of(assert.get_output());
    assert!(
        stderr.starts_with("error: no decision: the run failed: "),
        "{stderr}"
    );
    assert_eq!(stderr.lines().count(), 1);
    assert_eq!(fake.calls(), 1);
}

#[test]
fn a_labelled_question_keeps_its_words_on_a_retry_and_is_recorded_as_an_agents_own() {
    let fake = deciding("agy", "agy", "gemini-4-hydrogen");
    fake.set("stdout-1", &agy_stream(BAD));
    fake.set("stdout-2", &agy_stream(GOOD));
    let label = "is seventeen a prime number, by trial?";

    fake.stdout_of(&[
        "decision",
        "--label",
        label,
        "--prompt",
        "Is 17 prime?",
        "--format",
        SCHEMA,
    ]);

    let runs = crate::support::listed_runs(&fake);
    assert!(
        runs.contains("label=\"is seventeen a prime number, b…, retry 1\" run=2"),
        "{runs}"
    );
    assert!(runs.contains(&format!("label=\"{label}\" run=1")), "{runs}");
    assert!(fake.stdout_of(&["show", "1"]).contains(" step=ask"));
    let long = fake
        .super_code(&["decision", "--label", &"x".repeat(41), "--format", SCHEMA])
        .assert()
        .code(2);
    assert!(stderr_of(long.get_output()).contains("a label has at most 40 characters"));
}
