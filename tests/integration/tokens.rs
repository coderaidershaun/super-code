//! Provides the tests of a run's token counts — the tally of each model call while
//! the run goes, and the vendor's own total at its end — to support a person who
//! watches what a run costs so that a count is never doubled, lost or guessed.

use serde_json::{Value, json};

use crate::support::{Fake, fixture_path, wait_until};

/// Two model calls of Claude: the first comes in two messages of one id, the
/// second count of it the larger; then the result with Claude's own total.
const CLAUDE_STREAM: &str = r#"{"type":"system","subtype":"init","session_id":"00000000-0000-4000-8000-000000000301","model":"claude-haiku-5-5"}
{"type":"assistant","message":{"id":"msg_fixture_a","content":[{"type":"thinking","thinking":""}],"usage":{"input_tokens":2,"cache_creation_input_tokens":3000,"cache_read_input_tokens":1000,"output_tokens":3}},"session_id":"00000000-0000-4000-8000-000000000301"}
{"type":"assistant","message":{"id":"msg_fixture_a","content":[{"type":"text","text":"half way"}],"usage":{"input_tokens":2,"cache_creation_input_tokens":3000,"cache_read_input_tokens":1000,"output_tokens":40}},"session_id":"00000000-0000-4000-8000-000000000301"}
{"type":"assistant","message":{"id":"msg_fixture_b","content":[{"type":"text","text":"done"}],"usage":{"input_tokens":5,"cache_creation_input_tokens":100,"cache_read_input_tokens":4000,"output_tokens":7}},"session_id":"00000000-0000-4000-8000-000000000301"}
"#;

const CLAUDE_RESULT: &str = r#"{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"00000000-0000-4000-8000-000000000301","usage":{"input_tokens":7,"cache_creation_input_tokens":3100,"cache_read_input_tokens":5000,"output_tokens":60}}
"#;

/// A Claude process that writes a second result after a background task: its
/// `usage` counts the last turn only, its `modelUsage` the whole process.
const TWO_RESULTS: &str = r#"{"type":"result","subtype":"success","is_error":false,"result":"first","session_id":"00000000-0000-4000-8000-000000000301","total_cost_usd":0.004,"usage":{"input_tokens":6,"cache_creation_input_tokens":3000,"cache_read_input_tokens":5000,"output_tokens":50},"modelUsage":{"claude-haiku-5-5":{"inputTokens":6,"outputTokens":50,"cacheReadInputTokens":5000,"cacheCreationInputTokens":3000,"thinkingTokens":20}}}
{"type":"result","subtype":"success","is_error":false,"result":"second","session_id":"00000000-0000-4000-8000-000000000301","total_cost_usd":0.005,"usage":{"input_tokens":1,"cache_creation_input_tokens":100,"cache_read_input_tokens":4000,"output_tokens":10},"modelUsage":{"claude-haiku-5-5":{"inputTokens":7,"outputTokens":60,"cacheReadInputTokens":9000,"cacheCreationInputTokens":3100,"thinkingTokens":20}}}
"#;

/// The last line a held vendor writes: plain words, so no event and no count.
const ALL_WRITTEN: &str = "that is all the vendor wrote";

/// The record of run 1 of `fake` once the run has read every line of `stream`,
/// while its vendor holds; the vendor is then released and the run reaped. A
/// run reads its vendor's lines in order, so the last line is kept only after
/// every count before it is recorded: the test waits for that line, never for
/// the first count, which a loaded machine shows well before the last.
fn record_while_held(fake: &Fake, purpose: &str, stream: &str) -> Value {
    fake.set("stdout", &format!("{}\n{ALL_WRITTEN}\n", stream.trim_end()));
    fake.set("hold", "");
    let mut live = fake.spawn_super_code(&["run", "--purpose", purpose, "x"]);
    wait_until("the run has read all its vendor wrote", || {
        fake.super_code(&["show", "1", "--raw"])
            .output()
            .is_ok_and(|shown| String::from_utf8_lossy(&shown.stdout).contains(ALL_WRITTEN))
    });
    let mut seen: Value =
        serde_json::from_str(&fake.stdout_of(&["show", "1", "--json"])).expect("the record");
    let watched = fake.stdout_of(&["watch", "--once"]);
    fake.release();
    live.wait().expect("reap super-code");
    seen["watched"] = Value::from(watched);
    seen
}

#[test]
fn a_runs_tokens_are_counted_while_it_goes_and_the_vendors_total_ends_it() {
    // Claude: the last count of each model call, summed, before the run ends.
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    let counting = record_while_held(&fake, "ask-claude", CLAUDE_STREAM);
    // 2 + 5, 40 + 7, 1000 + 4000, 3000 + 100.
    assert_eq!(
        (
            &counting["status"],
            &counting["tokens_input"],
            &counting["tokens_output"],
            &counting["tokens_cache_read"],
            &counting["tokens_cache_write"]
        ),
        (
            &json!("running"),
            &json!(7),
            &json!(47),
            &json!(5000),
            &json!(3100)
        ),
        "claude's tally while it runs"
    );
    assert!(
        counting["watched"].as_str().expect("watched").contains(
            " parent=- skills=- tokens_from=turns tokens_input=7 tokens_output=47 cost_usd=-\n"
        ),
        "watch --once shows the tally: {}",
        counting["watched"]
    );

    // The vendor's own total replaces the tally when the run ends.
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.set("stdout", &format!("{CLAUDE_STREAM}{CLAUDE_RESULT}"));
    fake.stdout_of(&["run", "--purpose", "ask-claude", "x"]);
    let ended = fake.record("1");
    assert_eq!(
        (
            &ended["tokens_from"],
            &ended["tokens_output"],
            &ended["tokens_cache_read"]
        ),
        (&json!("end"), &json!(60), &json!(5000)),
        "claude's total at the end"
    );

    // A process that writes two results ends with the whole process counted.
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.set("stdout", &format!("{CLAUDE_STREAM}{TWO_RESULTS}"));
    fake.stdout_of(&["run", "--purpose", "ask-claude", "x"]);
    let ended = fake.record("1");
    assert_eq!(
        (
            &ended["tokens_from"],
            &ended["tokens_input"],
            &ended["tokens_output"],
            &ended["tokens_cache_read"],
            &ended["tokens_cache_write"],
            &ended["tokens_reasoning"],
            &ended["cost_usd"]
        ),
        (
            &json!("end"),
            &json!(7),
            &json!(60),
            &json!(9000),
            &json!(3100),
            &json!(20),
            &json!(0.005)
        ),
        "two results: the whole process"
    );

    // A run that ends without a total keeps its tally.
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.set("stdout", CLAUDE_STREAM);
    fake.set("exit", "1");
    fake.super_code(&["run", "--purpose", "ask-claude", "x"])
        .assert()
        .failure();
    let ended = fake.record("1");
    assert_eq!(
        (
            &ended["status"],
            &ended["tokens_from"],
            &ended["tokens_output"]
        ),
        (&json!("failed"), &json!("turns"), &json!(47)),
        "a failed run keeps its tally"
    );

    // Antigravity counts each step once, and its tally meets its total.
    let fake = Fake::replaying("agy", "agy_tool.jsonl");
    let stream = std::fs::read_to_string(fixture_path("agy_tool.jsonl")).expect("fixture");
    let lines: Vec<&str> = stream.lines().collect();
    let (result, steps) = lines.split_last().expect("lines");
    let repeated = steps.last().expect("a step");
    let stream = format!("{}\n{repeated}\n", steps.join("\n"));
    let counting = record_while_held(&fake, "ask-agy", &stream);
    let total: Value = serde_json::from_str(result).expect("result line");
    let total = &total["result"]["usage"];
    assert_eq!(
        (
            &counting["tokens_input"],
            &counting["tokens_output"],
            &counting["tokens_cache_read"]
        ),
        (
            &total["input_tokens"],
            &total["output_tokens"],
            &total["cache_read_tokens"]
        ),
        "agy's tally meets its total"
    );

    // A vendor that reports only at the end has no count while it runs.
    let fake = Fake::replaying("codex", "codex_tool.jsonl");
    let stream = std::fs::read_to_string(fixture_path("codex_tool.jsonl")).expect("fixture");
    let without_end: Vec<&str> = stream
        .lines()
        .filter(|line| !line.contains("turn.completed"))
        .collect();
    let running = record_while_held(&fake, "ask-codex", &without_end.join("\n"));
    assert_eq!(
        (
            &running["status"],
            &running["tokens_from"],
            &running["tokens_output"]
        ),
        (&json!("running"), &Value::Null, &Value::Null),
        "codex has no count while it runs"
    );
}
