//! Provides refusals and failed streams, to support precise vendor diagnostics
//! so that a failed call is recorded and a rejected one never starts.

use super::vendors::tools;
use crate::support::{Fake, assert_has, events, listed_runs, only, stderr_of, types};

mod recovery;

#[test]
fn a_native_child_finishing_late_cannot_clear_its_parents_pause_or_report() {
    for (vendor, body) in [
        (
            "claude",
            r#"{"type":"system","subtype":"init","session_id":"parent"}
{"type":"result","session_id":"parent","result":"parent progress","is_error":true,"error":"rate_limit"}
{"type":"result","parent_tool_use_id":"tool","session_id":"child","result":"child done","is_error":false}"#,
        ),
        (
            "agy",
            r#"{"event":"init","conversation_id":"parent"}
{"event":"step_update","step_update":{"step_type":"subagent","subagent_info":{"subagents":[{"conversation_id":"child"}]}}}
{"event":"result","result":{"conversation_id":"parent","status":"ERROR","response":"parent progress","error":{"code":429}}}
{"event":"result","result":{"conversation_id":"child","status":"SUCCESS","response":"child done"}}"#,
        ),
    ] {
        let fake = tools(vendor);
        fake.set("stdout", body);
        let mut command = fake.super_code(&["run", "--purpose", &format!("ask-{vendor}"), "task"]);
        command.env("SUPER_CODE_JOB", "7").assert().code(1);
        let run = fake.record("1");
        assert_eq!(run["session_id"], "parent");
        assert_eq!(run["interruption"], "capacity");
        assert_eq!(run["final_message"], "parent progress");
        let directory = events(&fake.stdout_of(&["sessions", "7"]));
        assert_eq!(
            directory[0]["native_session_ids"],
            serde_json::json!(["child"])
        );
        assert!(
            fake.stdout_of(&["show", "1", "--raw"])
                .contains("child done")
        );
    }
}

#[test]
fn overlapping_native_messages_do_not_supply_the_parents_partial_answer() {
    for (vendor, body) in [
        (
            "claude",
            r#"{"type":"system","subtype":"init","session_id":"parent"}
{"type":"assistant","message":{"content":[{"type":"text","text":"parent progress"}]}}
{"type":"assistant","parent_tool_use_id":"a","session_id":"child","message":{"content":[{"type":"text","text":"child text"}]}}
{"type":"rate_limit_event","parent_tool_use_id":"a","session_id":"child","rate_limit_info":{"status":"rejected"}}"#,
        ),
        (
            "agy",
            r#"{"event":"init","conversation_id":"parent"}
{"event":"step_update","step_update":{"step_type":"subagent","subagent_info":{"subagents":[{"conversation_id":"child"}]}}}
{"event":"step_update","step_update":{"conversation_id":"parent","step_index":1,"step_type":"agent_response","state":"ACTIVE","text_delta":"parent progress"}}
{"event":"step_update","step_update":{"conversation_id":"child","step_index":1,"step_type":"agent_response","state":"DONE","text_delta":"child text"}}"#,
        ),
    ] {
        let fake = tools(vendor);
        fake.set("stdout", body);
        fake.stdout_of(&["run", "--purpose", &format!("ask-{vendor}"), "task"]);
        let run = fake.record("1");
        assert_eq!(run["session_id"], "parent");
        assert_eq!(run["final_message"], "parent progress", "{vendor}");
        assert!(
            fake.stdout_of(&["show", "1", "--raw"])
                .contains("child text")
        );
    }
}

#[test]
fn terminal_limits_keep_the_handoff_even_on_exit_zero() {
    for (vendor, line, reason) in [
        (
            "claude",
            r#"{"type":"result","subtype":"success","stop_reason":"max_tokens","session_id":"s","result":"partial"}"#,
            "turn_limit",
        ),
        (
            "claude",
            r#"{"type":"result","subtype":"error_max_turns","session_id":"s"}"#,
            "turn_limit",
        ),
        (
            "claude",
            r#"{"type":"assistant","session_id":"s","message":{"stop_reason":"max_tokens","content":[{"type":"text","text":"partial"}]}}"#,
            "turn_limit",
        ),
        (
            "claude",
            r#"{"type":"assistant","session_id":"s","error":"rate_limit","message":{"content":[{"type":"text","text":"Retry later."}]}}"#,
            "capacity",
        ),
        (
            "claude",
            r#"{"type":"result","is_error":true,"result":"You've hit your limit · resets 4pm","session_id":"s"}"#,
            "capacity",
        ),
        (
            "codex",
            r#"{"type":"thread.started","thread_id":"s"}
{"type":"turn.failed","error":{"code":"context_length_exceeded","message":"shorten input"}}"#,
            "context",
        ),
        (
            "codex",
            r#"{"type":"thread.started","thread_id":"s"}
{"type":"error","message":"You've hit your usage limit. Try again later."}"#,
            "capacity",
        ),
        (
            "agy",
            r#"{"event":"result","result":{"status":"SUCCESS","finished_reason":"MAX_TOKENS","conversation_id":"s","response":"partial"}}"#,
            "turn_limit",
        ),
        (
            "agy",
            r#"{"event":"result","result":{"status":"ERROR","conversation_id":"s","error":{"code":"RESOURCE_EXHAUSTED","message":"out"}}}"#,
            "capacity",
        ),
        (
            "agy",
            r#"{"event":"step_update","step_update":{"conversation_id":"s","step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"par"}}
{"event":"step_update","step_update":{"step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"tial"}}
{"event":"error","error":{"code":429}}"#,
            "capacity",
        ),
        (
            "copilot",
            r#"{"type":"session.start","data":{"sessionId":"s"}}
{"type":"session.error","data":{"message":"Rate limit exceeded"}}"#,
            "capacity",
        ),
        (
            "cursor",
            r#"{"type":"error","session_id":"s","message":"Insufficient quota"}"#,
            "capacity",
        ),
    ] {
        let fake = tools(vendor);
        fake.set("stdout", line);
        let mut command = fake.super_code(&["run", "--purpose", &format!("ask-{vendor}"), "task"]);
        command.env("SUPER_CODE_JOB", "7");
        let failed = command.assert().code(1);
        let stream = events(&String::from_utf8_lossy(&failed.get_output().stdout));
        let result = only(&stream, "result");
        let session = &events(&fake.stdout_of(&["sessions", "7"]))[0];
        for item in [result, session, &fake.record("1")] {
            assert_eq!(item["status"], "failed", "{line}");
            assert_eq!(item["interruption"], reason, "{line}");
            assert_eq!(item["session_id"], "s", "{line}");
        }
        assert_eq!(session["cwd"], fake.work().to_str().unwrap());
        assert!(
            fake.stdout_of(&["show", "1"])
                .contains(&format!("interruption={reason}"))
        );
        if line.contains("tial\"") {
            assert_eq!(result["final_message"], "partial");
        }
    }
}

#[test]
fn capacity_diagnostics_cover_plain_failures_and_structured_error_envelopes() {
    for (vendor, message, exit, reason) in [
        (
            "codex",
            "Error: You've hit your usage limit. Try again in two hours.",
            "1",
            "capacity",
        ),
        (
            "claude",
            r#"{"type":"result","is_error":true,"errors":[{"error":{"status_code":429}}]}"#,
            "0",
            "capacity",
        ),
        (
            "codex",
            r#"{"type":"turn.failed","error":{"error":{"code":"context_length_exceeded"}}}"#,
            "0",
            "context",
        ),
        (
            "agy",
            r#"{"event":"result","result":{"status":"ERROR","error":{"code":"429"}}}"#,
            "0",
            "capacity",
        ),
        (
            "agy",
            r#"{"event":"result","result":{"status":"SUCCESS","finish_reason":"TURN_LIMIT"}}"#,
            "0",
            "turn_limit",
        ),
    ] {
        let fake = tools(vendor);
        fake.set("exit", exit);
        fake.set("stdout", message);
        let run = fake
            .super_code(&["run", "--purpose", &format!("ask-{vendor}"), "x"])
            .assert()
            .code(1);
        let stream = events(&String::from_utf8_lossy(&run.get_output().stdout));
        assert_eq!(only(&stream, "result")["interruption"], reason, "{message}");
        assert_eq!(fake.record("1")["interruption"], reason, "{message}");
    }
}

#[test]
fn a_changed_vendor_session_reports_its_own_cost_on_continuation() {
    let fake = tools("claude");
    fake.set(
        "stdout",
        r#"{"type":"result","session_id":"first","total_cost_usd":0.6}"#,
    );
    fake.stdout_of(&["run", "--purpose", "ask-claude", "a"]);
    fake.set(
        "stdout",
        r#"{"type":"result","session_id":"second","total_cost_usd":0.1}"#,
    );
    fake.stdout_of(&["run", "--resume", "1", "b"]);
    let record = fake.record("2");
    assert_eq!(record["resumed_from"], 1);
    assert_eq!(record["session_id"], "second");
    assert_eq!(record["cost_usd"], 0.1);
}

#[test]
fn only_unrecovered_transport_errors_pause_the_vendor_for_reconnection() {
    for (vendor, event) in [
        (
            "codex",
            r#"{"type":"turn.failed","error":{"message":"stream disconnected before completion"}}"#,
        ),
        (
            "claude",
            r#"{"type":"result","is_error":true,"error":{"code":"ENETUNREACH"}}"#,
        ),
        (
            "agy",
            r#"{"event":"result","result":{"status":"ERROR","error":{"message":"network is unreachable"}}}"#,
        ),
        (
            "copilot",
            r#"{"type":"session.error","data":{"message":"getaddrinfo EAI_AGAIN"}}"#,
        ),
        (
            "cursor",
            r#"{"type":"error","message":"connection reset by peer"}"#,
        ),
    ] {
        let fake = tools(vendor);
        fake.set("stdout", event);
        fake.refused(&["run", "--purpose", &format!("ask-{vendor}"), "x"], 1);
        assert_eq!(fake.record("1")["interruption"], "network", "{event}");
    }
    let fake = tools("codex");
    let reply = crate::support::streams::codex_stream("Tested connection reset by peer.");
    let warning = r#"{"type":"error","message":"stream disconnected before completion"}"#;
    fake.set("stdout", &format!("{warning}\n{reply}"));
    fake.set("stderr", "network is unreachable");
    fake.stdout_of(&["run", "--purpose", "ask-codex", "x"]);
    assert!(fake.record("1")["interruption"].is_null());
    fake.set(
        "stdout",
        "Error: error sending request for url (https://example.invalid)",
    );
    fake.set("stderr", "");
    fake.set("exit", "1");
    fake.refused(&["run", "--purpose", "ask-codex", "x"], 1);
    assert_eq!(fake.record("2")["interruption"], "network");
}

#[test]
fn a_recovered_warning_or_an_assistant_discussing_limits_is_not_a_failure() {
    let fake = tools("codex");
    let reply = crate::support::streams::codex_stream(
        "Tested context_length_exceeded and insufficient quota.",
    );
    let warning = r#"{"type":"error","message":"rate limit exceeded, reconnecting"}"#;
    fake.set(
        "stdout",
        &format!("Usage limit reached\n{warning}\n{reply}"),
    );
    fake.set("stderr", "earlier error: rate limit exceeded");
    fake.stdout_of(&["run", "--purpose", "ask-codex", "x"]);
    assert!(fake.record("1")["interruption"].is_null());
}

#[test]
fn a_resumed_session_survives_an_early_vendor_exit_without_a_new_id() {
    let fake = tools("codex");
    fake.stdout_of(&["run", "--purpose", "ask-codex", "x"]);
    let original = fake.record("1");
    fake.set("exit", "1");
    fake.set("stdout", r#"{"type":"thread.started","thread_id":" "}"#);
    fake.set(
        "stderr",
        "HTTP 429 Too Many Requests\ntrace\n1\n2\n3\n4\n5\n6",
    );
    let failed = fake
        .super_code(&["run", "--resume", "1", "continue"])
        .assert()
        .code(1);
    let stream = events(&String::from_utf8_lossy(&failed.get_output().stdout));
    for item in [only(&stream, "result"), &fake.record("2")] {
        assert_eq!(item["session_id"], original["session_id"]);
        assert_eq!(item["interruption"], "capacity");
    }
}

#[test]
fn vendor_failures_keep_vendor_words_and_deduplicate_repeated_errors() {
    let bad_effort = r#"has no "max" effort (available: low, medium, high, xhigh)"#;
    let claude = "issue with the selected model (no-such-model)";
    let copilot = r#""no-such-model" is not available"#;
    for (vendor, fixture, reason) in [
        ("claude", "bad_model", claude),
        ("codex", "bad_model", "is not supported"),
        ("agy", "bad_effort", bad_effort),
        ("copilot", "bad_model", copilot),
    ] {
        let fake = Fake::replaying(vendor, &format!("{vendor}_{fixture}.jsonl"));
        fake.set("exit", "1");
        let mut run = fake.super_code(&["run", "--purpose", &format!("ask-{vendor}")]);
        let args = ["--model", "no-such-model", "--allow-inexact", "x"];
        let failed = run.args(args).assert().code(1);
        let out = failed.get_output();
        assert_has(&stderr_of(out), &["run 1 ended as failed"]);
        let stream = events(&String::from_utf8_lossy(&out.stdout));
        let errors: Vec<_> = stream.iter().filter(|e| e["type"] == "error").collect();
        // Codex also emits an independent warning before the repeated failure.
        let count = if vendor == "codex" { 2 } else { 1 };
        assert_eq!(errors.len(), count, "{vendor}: {errors:?}");
        let last = errors.last().unwrap();
        assert_has(last["message"].as_str().unwrap(), &[reason]);
        assert_eq!(only(&stream, "result")["status"], "failed", "{vendor}");
        assert_eq!(fake.record("1")["status"], "failed", "{vendor}");
    }
}

#[test]
fn cursor_preserves_stream_errors_and_falls_back_to_stderr() {
    let fake = tools("cursor");
    let message = "Error: Authentication required. Please run 'agent login' first";
    fake.set("stderr", &format!("{message}\n"));
    fake.set("exit", "1");
    let stderr = format!("`cursor-agent` exited with status 1: {message}");
    let args = ["run", "--purpose", "ask-cursor", "x"];
    for (stdout, expected) in [
        ("", stderr.as_str()),
        (r#"{"type":"error"}"#, "cursor-agent reported an error"),
    ] {
        fake.set("stdout", stdout);
        let failed = fake.super_code(&args).assert().code(1);
        let stream = events(&String::from_utf8_lossy(&failed.get_output().stdout));
        assert_eq!(types(&stream), ["started", "error", "result"]);
        assert_eq!(stream[1]["message"], expected);
        assert_eq!(stream[2]["exit_code"], 1);
        assert_eq!(stream[2]["status"], "failed");
    }
}

#[test]
fn missing_copilot_leaves_no_run() {
    let none = Fake::without_vendor();
    let reason = "`copilot` is not on PATH, so GitHub Copilot CLI cannot run";
    none.rejects(&["run", "--purpose", "ask-copilot", "x"], reason);
    assert!(listed_runs(&none).is_empty());
}

#[test]
fn vendor_effort_must_match_model_or_catalog_before_start() {
    let reject = |vendor, model, effort| {
        let fake = tools(vendor);
        let result = fake.model_run(vendor, model, effort).assert().code(1);
        assert_eq!(fake.args(), None, "{model}");
        assert!(listed_runs(&fake).is_empty(), "{model}");
        stderr_of(result.get_output())
    };
    let levels = "low, medium, high, xhigh";
    let mismatch = "which states effort low, at effort high";
    let planner = "gemini-pro-orchestrator-neon";
    for (model, effort, reason) in [
        ("gemini-4-hydrogen-low", "high", mismatch),
        (planner, "medium", "adjustable effort"),
        ("gemini-4-hydrogen", "max", levels),
        ("gemini-4-neon-max", "max", levels),
        ("gemini-4-carbon", "xhigh", "low, medium, high"),
    ] {
        assert_has(&reject("agy", model, effort), &[reason]);
    }
    let unknown = reject("claude", "claude-3-haiku", "low");
    let aliases = "it accepts the aliases fable, opus, sonnet and haiku";
    assert_has(&unknown, &["does not know that model's levels", aliases]);
    let none = reject("cursor", "composer-2.5", "high");
    let named = reject("cursor", "gpt-5.5-extra-high", "high");
    let missing = "which names no effort, at effort high";
    assert_has(&none, &[missing, "such as gpt-5.4-high"]);
    assert_has(&named, &["which names effort xhigh, at effort high"]);
    let fake = tools("codex");
    let catalog = r#"{"models":[{"slug":"gpt-small","supported_reasoning_levels":[{"effort":"low"},{"effort":"medium"}]}]}"#;
    std::fs::write(fake.path("codex-home/models_cache.json"), catalog).unwrap();
    let codex = |model, effort| fake.model_run("codex", model, effort).assert();
    let failed = codex("gpt-small", "high").code(1);
    let reason = "codex cannot run model gpt-small at effort high; it accepts low, medium";
    assert_has(&stderr_of(failed.get_output()), &[reason]);
    assert_eq!(fake.calls(), 0);
    codex("gpt-small", "medium").success();
    codex("gpt-other", "high").success();
}

#[test]
fn aliases_and_embedded_efforts_are_accepted() {
    let accept = |vendor, model, effort| {
        let fake = tools(vendor);
        fake.model_run(vendor, model, effort).assert().success();
    };
    for model in ["opus", "sonnet[1m]", "claude-haiku-5-5", "claude-fable-5-2"] {
        accept("claude", model, "max");
    }
    let bracket = "claude-sonnet-5[thinking=true,context=1m,effort=high]";
    for (model, effort) in [
        ("gpt-5.5-extra-high", "xhigh"),
        ("gpt-5.4-xhigh", "xhigh"),
        ("claude-opus-4-8-thinking-max", "max"),
        ("claude-4.6-sonnet-medium-thinking", "medium"),
        (bracket, "high"),
    ] {
        accept("cursor", model, effort);
    }
}

#[test]
fn inexact_run_records_the_exact_refusal_as_a_warning() {
    let fake = tools("claude");
    let run = |effort| fake.model_run("claude", "claude-sonnet-4-6", effort);
    let invalid = run("ultra").assert().code(2);
    let values = "[possible values: low, medium, high, xhigh, max]";
    assert_has(&stderr_of(invalid.get_output()), &[values]);
    let reason = "claude cannot run model claude-sonnet-4-6 at effort xhigh; it accepts low, \
                medium, high, max for that model";
    let error = format!("error: {reason}; pass --allow-inexact to run anyway\n");
    run("xhigh").assert().code(1).stderr(error);
    assert_eq!(fake.calls(), 0);
    assert!(listed_runs(&fake).is_empty());
    let allowed = run("xhigh")
        .arg("--allow-inexact")
        .assert()
        .success()
        .stderr(format!("warning: {reason}; running anyway\n"));
    let stream = events(&String::from_utf8_lossy(&allowed.get_output().stdout));
    assert_eq!(only(&stream, "started")["inexact"], reason);
    assert_eq!(fake.record("1")["inexact"], reason);
}
