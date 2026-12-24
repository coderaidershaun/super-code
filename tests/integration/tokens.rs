//! Provides tests of live token counts, to support accurate costs so that
//! repeated reports, interrupted runs and final totals never double count.

use serde_json::Value;

use crate::support::{Fake, wait_until};

/// The first model call reports two different totals under one message id.
const CLAUDE_STREAM: &str = r#"{"type":"system","subtype":"init","session_id":"00000000-0000-4000-8000-000000000301","model":"claude-haiku-5-5"}
{"type":"assistant","message":{"id":"msg_fixture_a","content":[{"type":"thinking","thinking":""}],"usage":{"input_tokens":2,"cache_creation_input_tokens":3000,"cache_read_input_tokens":1000,"output_tokens":3}},"session_id":"00000000-0000-4000-8000-000000000301"}
{"type":"assistant","message":{"id":"msg_fixture_a","content":[{"type":"text","text":"half way"}],"usage":{"input_tokens":2,"cache_creation_input_tokens":3000,"cache_read_input_tokens":1000,"output_tokens":40}},"session_id":"00000000-0000-4000-8000-000000000301"}
{"type":"assistant","message":{"id":"msg_fixture_b","content":[{"type":"text","text":"done"}],"usage":{"input_tokens":5,"cache_creation_input_tokens":100,"cache_read_input_tokens":4000,"output_tokens":7}},"session_id":"00000000-0000-4000-8000-000000000301"}
"#;

const CLAUDE_RESULT: &str = r#"{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"00000000-0000-4000-8000-000000000301","usage":{"input_tokens":7,"cache_creation_input_tokens":3100,"cache_read_input_tokens":5000,"output_tokens":60}}
"#;

/// After a background task, `usage` covers one turn, `modelUsage` the entire process.
const TWO_RESULTS: &str = r#"{"type":"result","subtype":"success","is_error":false,"result":"first","session_id":"00000000-0000-4000-8000-000000000301","total_cost_usd":0.004,"usage":{"input_tokens":6,"cache_creation_input_tokens":3000,"cache_read_input_tokens":5000,"output_tokens":50},"modelUsage":{"claude-haiku-5-5":{"inputTokens":6,"outputTokens":50,"cacheReadInputTokens":5000,"cacheCreationInputTokens":3000,"thinkingTokens":20}}}
{"type":"result","subtype":"success","is_error":false,"result":"second","session_id":"00000000-0000-4000-8000-000000000301","total_cost_usd":0.005,"usage":{"input_tokens":1,"cache_creation_input_tokens":100,"cache_read_input_tokens":4000,"output_tokens":10},"modelUsage":{"claude-haiku-5-5":{"inputTokens":7,"outputTokens":60,"cacheReadInputTokens":9000,"cacheCreationInputTokens":3100,"thinkingTokens":20}}}
"#;

// The final line proves every earlier count was recorded before we read the tally.
fn while_held(vendor: &str, stream: &str) -> (Value, String) {
    let fake = Fake::without_vendor();
    fake.install(vendor);
    let marker = "end of stream";
    fake.set("stdout", &format!("{}\n{marker}\n", stream.trim_end()));
    fake.set("hold", "");
    let mut live = fake.spawn_super_code(&["run", "--purpose", &format!("ask-{vendor}"), "x"]);
    wait_until("vendor started", || fake.calls() == 1);
    let raw = || fake.stdout_of(&["show", "1", "--raw"]);
    wait_until("last line", || raw().contains(marker));
    let record = fake.record("1");
    let watched = fake.stdout_of(&["watch", "--once"]);
    fake.release();
    live.wait().unwrap();
    assert_eq!(record["status"], "running");
    (record, watched)
}

#[test]
fn claude_counts_each_message_once_and_uses_the_last_process_total_if_present() {
    let (running, watched) = while_held("claude", CLAUDE_STREAM);
    let tally = " parent=- skills=- tokens_from=turns tokens_input=7 tokens_output=47 cost_usd=-\n";
    assert!(watched.contains(tally));
    assert_eq!(running["tokens_input"], 7);
    assert_eq!(running["tokens_output"], 47);
    assert_eq!(running["tokens_cache_read"], 5000);
    assert_eq!(running["tokens_cache_write"], 3100);
    for (result, code, source, output, read) in [
        ("", 1, "turns", 47, 5000),
        (CLAUDE_RESULT, 0, "end", 60, 5000),
        (TWO_RESULTS, 0, "end", 60, 9000),
    ] {
        let fake = Fake::without_vendor();
        fake.install("claude");
        fake.set("stdout", &format!("{CLAUDE_STREAM}{result}"));
        fake.set("exit", &code.to_string());
        let run = ["run", "--purpose", "ask-claude", "x"];
        fake.super_code(&run).assert().code(code);
        let ended = fake.record("1");
        assert_eq!(ended["tokens_input"], 7);
        assert_eq!(ended["tokens_cache_write"], 3100);
        let status = if code == 0 { "completed" } else { "failed" };
        assert_eq!(ended["status"], status);
        assert_eq!(ended["tokens_from"], source);
        assert_eq!(ended["tokens_output"], output);
        assert_eq!(ended["tokens_cache_read"], read);
        if result == TWO_RESULTS {
            assert_eq!(ended["tokens_reasoning"], 20);
            assert_eq!(ended["cost_usd"], 0.005);
        }
    }
}

#[test]
fn repeated_agy_steps_count_once_and_codex_waits_for_its_total() {
    let fixture = |stream: &'static str| stream.trim_end().rsplit_once('\n').unwrap();
    let (steps, result) = fixture(include_str!("../fixtures/agy_tool.jsonl"));
    let last = steps.lines().last().unwrap();
    let (live, _) = while_held("agy", &format!("{steps}\n{last}"));
    let total = &serde_json::from_str::<Value>(result).unwrap()["result"]["usage"];
    assert_eq!(live["tokens_input"], total["input_tokens"]);
    assert_eq!(live["tokens_output"], total["output_tokens"]);
    assert_eq!(live["tokens_cache_read"], total["cache_read_tokens"]);
    let (steps, result) = fixture(include_str!("../fixtures/codex_tool.jsonl"));
    assert!(result.contains("turn.completed"));
    let (live, _) = while_held("codex", steps);
    assert!(live["tokens_from"].is_null());
    assert!(live["tokens_output"].is_null());
}

#[test]
fn an_interrupted_result_preserves_each_reported_counter_and_previous_cost() {
    use crate::support::{database, events, only};
    for url in [
        None,
        database::server().map(|server| server.new_database("usage")),
    ] {
        database::record_new_fakes_in(url.as_deref());
        let fake = Fake::without_vendor();
        database::record_new_fakes_in(None);
        fake.install("claude");
        let cmd = ["run", "--purpose", "ask-claude", "task"];
        for (number, partial, output) in
            [("1", r#","usage":{"output_tokens":53}"#, 53), ("2", "", 47)]
        {
            fake.set("stdout", &format!(r#"{CLAUDE_STREAM}{{"type":"result","is_error":true,"result":"Rate limit reached"{partial}}}"#));
            let failed = fake.super_code(&cmd).assert().code(1);
            let stream = events(std::str::from_utf8(&failed.get_output().stdout).unwrap());
            let final_counts = &only(&stream, "result")["usage"];
            let row = fake.record(number);
            assert_eq!(row["tokens_from"], "turns");
            assert_eq!(final_counts["input_tokens"], 7);
            assert_eq!(final_counts["input_tokens"], row["tokens_input"]);
            assert_eq!(final_counts["output_tokens"], output);
            assert_eq!(final_counts["output_tokens"], row["tokens_output"]);
            assert_eq!(row["tokens_cache_read"], 5000);
        }
        fake.set("stdout", r#"{"type":"result","total_cost_usd":0.10,"usage":{"input_tokens":500,"output_tokens":20}}
{"type":"result","usage":{"input_tokens":5,"output_tokens":1}}"#);
        fake.stdout_of(&cmd);
        let row = fake.record("3");
        assert_eq!(row["tokens_input"], 505);
        assert_eq!(row["tokens_output"], 21);
        assert_eq!(row["cost_usd"], 0.1);
    }
}
