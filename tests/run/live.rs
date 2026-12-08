//! Tests of the token counts a run shows while it goes, to support a live view of
//! spend so that a person sees every agent's tokens before its run ends.

use std::time::{Duration, Instant};

use serde_json::Value;

use crate::support::Fake;

/// Two model calls of Claude: the first comes in two messages of one id, the
/// second count of it the larger; then the result with Claude's own total.
const CLAUDE_STREAM: &str = r#"{"type":"system","subtype":"init","session_id":"00000000-0000-4000-8000-000000000301","model":"claude-haiku-5-5"}
{"type":"assistant","message":{"id":"msg_fixture_a","content":[{"type":"thinking","thinking":""}],"usage":{"input_tokens":2,"cache_creation_input_tokens":3000,"cache_read_input_tokens":1000,"output_tokens":3}},"session_id":"00000000-0000-4000-8000-000000000301"}
{"type":"assistant","message":{"id":"msg_fixture_a","content":[{"type":"text","text":"half way"}],"usage":{"input_tokens":2,"cache_creation_input_tokens":3000,"cache_read_input_tokens":1000,"output_tokens":40}},"session_id":"00000000-0000-4000-8000-000000000301"}
{"type":"assistant","message":{"id":"msg_fixture_b","content":[{"type":"text","text":"done"}],"usage":{"input_tokens":5,"cache_creation_input_tokens":100,"cache_read_input_tokens":4000,"output_tokens":7}},"session_id":"00000000-0000-4000-8000-000000000301"}
"#;

const CLAUDE_RESULT: &str = r#"{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"00000000-0000-4000-8000-000000000301","usage":{"input_tokens":7,"cache_creation_input_tokens":3100,"cache_read_input_tokens":5000,"output_tokens":60}}
"#;

fn record(fake: &Fake, run: &str) -> Value {
    serde_json::from_str(&fake.stdout_of(&["show", run, "--json"])).expect("json")
}

/// The record of run 1 once its counts come from the tally, while it still runs.
fn record_while_counting(fake: &Fake) -> Value {
    let started = Instant::now();
    loop {
        let shown = fake.super_code(&["show", "1", "--json"]).output();
        if let Ok(output) = shown
            && let Ok(record) = serde_json::from_slice::<Value>(&output.stdout)
            && record["tokens_from"] == "turns"
        {
            return record;
        }
        // A loaded machine starts a vendor slowly.
        assert!(started.elapsed().as_secs() < 120, "the run never counted");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn a_claude_run_shows_the_tokens_of_each_model_call_before_it_ends() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.set("stdout", CLAUDE_STREAM);
    fake.set("sleep", "4");
    let mut live = fake.spawn_super_code(&["run", "--purpose", "ask-claude", "x"]);

    let counting = record_while_counting(&fake);

    assert_eq!(counting["status"], "running");
    // The last count of each call, summed: 2 + 5, 40 + 7, 1000 + 4000, 3000 + 100.
    assert_eq!(counting["tokens_input"], 7);
    assert_eq!(counting["tokens_output"], 47);
    assert_eq!(counting["tokens_cache_read"], 5000);
    assert_eq!(counting["tokens_cache_write"], 3100);
    let watched = fake.stdout_of(&["watch", "--once"]);
    assert!(
        watched.contains(
            " parent=- skills=- tokens_from=turns tokens_input=7 tokens_output=47 cost_usd=-\n"
        ),
        "{watched}"
    );
    live.wait().expect("reap super-code");
}

#[test]
fn the_vendors_own_total_replaces_the_tally_when_the_run_ends() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.set("stdout", &format!("{CLAUDE_STREAM}{CLAUDE_RESULT}"));

    fake.stdout_of(&["run", "--purpose", "ask-claude", "x"]);

    let ended = record(&fake, "1");
    assert_eq!(ended["tokens_from"], "end");
    assert_eq!(ended["tokens_output"], 60);
    assert_eq!(ended["tokens_cache_read"], 5000);
}

#[test]
fn a_run_that_ends_without_a_total_keeps_its_tally() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.set("stdout", CLAUDE_STREAM);
    fake.set("exit", "1");

    fake.super_code(&["run", "--purpose", "ask-claude", "x"])
        .assert()
        .failure();

    let ended = record(&fake, "1");
    assert_eq!(ended["status"], "failed");
    assert_eq!(ended["tokens_from"], "turns");
    assert_eq!(ended["tokens_output"], 47);
}

#[test]
fn an_agy_run_counts_each_step_once_and_its_tally_meets_its_total() {
    let fake = Fake::replaying("agy", "agy_tool.jsonl");
    let stream =
        std::fs::read_to_string(crate::support::fixture_path("agy_tool.jsonl")).expect("fixture");
    // Every line but the result, with the last step reported twice.
    let lines: Vec<&str> = stream.lines().collect();
    let (result, steps) = lines.split_last().expect("lines");
    let repeated = steps.last().expect("a step");
    fake.set("stdout", &format!("{}\n{repeated}\n", steps.join("\n")));
    fake.set("sleep", "4");
    let mut live = fake.spawn_super_code(&["run", "--purpose", "ask-agy", "x"]);

    let counting = record_while_counting(&fake);

    let total: Value = serde_json::from_str(result).expect("result line");
    let total = &total["result"]["usage"];
    assert_eq!(counting["tokens_input"], total["input_tokens"]);
    assert_eq!(counting["tokens_output"], total["output_tokens"]);
    assert_eq!(counting["tokens_cache_read"], total["cache_read_tokens"]);
    live.wait().expect("reap super-code");
}

#[test]
fn a_vendor_that_reports_only_at_the_end_has_no_count_while_it_runs() {
    let fake = Fake::replaying("codex", "codex_tool.jsonl");
    let stream =
        std::fs::read_to_string(crate::support::fixture_path("codex_tool.jsonl")).expect("fixture");
    let without_end: Vec<&str> = stream
        .lines()
        .filter(|line| !line.contains("turn.completed"))
        .collect();
    fake.set("stdout", &(without_end.join("\n") + "\n"));
    fake.set("sleep", "3");
    let mut live = fake.spawn_super_code(&["run", "--purpose", "ask-codex", "x"]);

    let started = Instant::now();
    let running = loop {
        let shown = fake.super_code(&["show", "1", "--json"]).output();
        if let Ok(output) = shown
            && let Ok(record) = serde_json::from_slice::<Value>(&output.stdout)
            && record["session_id"].is_string()
        {
            break record;
        }
        assert!(started.elapsed().as_secs() < 120, "the run never started");
        std::thread::sleep(Duration::from_millis(100));
    };

    assert_eq!(running["status"], "running");
    assert_eq!(running["tokens_from"], Value::Null);
    assert_eq!(running["tokens_output"], Value::Null);
    live.wait().expect("reap super-code");
}

/// A Claude process that writes a second result after a background task: its
/// `usage` counts the last turn only, its `modelUsage` the whole process.
const TWO_RESULTS: &str = r#"{"type":"result","subtype":"success","is_error":false,"result":"first","session_id":"00000000-0000-4000-8000-000000000301","total_cost_usd":0.004,"usage":{"input_tokens":6,"cache_creation_input_tokens":3000,"cache_read_input_tokens":5000,"output_tokens":50},"modelUsage":{"claude-haiku-5-5":{"inputTokens":6,"outputTokens":50,"cacheReadInputTokens":5000,"cacheCreationInputTokens":3000,"thinkingTokens":20}}}
{"type":"result","subtype":"success","is_error":false,"result":"second","session_id":"00000000-0000-4000-8000-000000000301","total_cost_usd":0.005,"usage":{"input_tokens":1,"cache_creation_input_tokens":100,"cache_read_input_tokens":4000,"output_tokens":10},"modelUsage":{"claude-haiku-5-5":{"inputTokens":7,"outputTokens":60,"cacheReadInputTokens":9000,"cacheCreationInputTokens":3100,"thinkingTokens":20}}}
"#;

#[test]
fn a_claude_process_that_writes_two_results_ends_with_the_whole_process_counted() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.set("stdout", &format!("{CLAUDE_STREAM}{TWO_RESULTS}"));

    fake.stdout_of(&["run", "--purpose", "ask-claude", "x"]);

    let ended = record(&fake, "1");
    assert_eq!(ended["tokens_from"], "end");
    assert_eq!(ended["tokens_input"], 7);
    assert_eq!(ended["tokens_output"], 60);
    assert_eq!(ended["tokens_cache_read"], 9000);
    assert_eq!(ended["tokens_cache_write"], 3100);
    assert_eq!(ended["tokens_reasoning"], 20);
    assert_eq!(ended["cost_usd"], 0.005);
}
