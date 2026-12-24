//! Provides provider failure replays, to support session recovery so that
//! an unavailable service preserves the same conversation and checkout.

use super::{events, only, tools};

#[test]
fn provider_termination_codes_survive_the_stream_and_store() {
    for (vendor, line, reason) in [
        (
            "claude",
            r#"{"type":"assistant","error":"authentication_failed","message":{"content":[]}}"#,
            "access",
        ),
        (
            "claude",
            r#"{"type":"result","is_error":true,"terminal_reason":"api_error","api_error_status":529}"#,
            "unavailable",
        ),
        (
            "claude",
            r#"{"type":"result","subtype":"error_during_execution","startup_failure_reason":"gateway_signin_required"}"#,
            "access",
        ),
        (
            "claude",
            r#"{"type":"result","terminal_reason":"blocking_limit"}"#,
            "context",
        ),
        (
            "claude",
            r#"{"type":"result","terminal_reason":"budget_exhausted"}"#,
            "turn_limit",
        ),
        (
            "claude",
            r#"{"type":"assistant","aborted":true,"message":{"content":[]}}"#,
            "interrupted",
        ),
        (
            "claude",
            r#"{"type":"result","terminal_reason":"aborted_tools"}"#,
            "interrupted",
        ),
        (
            "codex",
            r#"{"type":"turn.failed","error":{"message":"unexpected status 401 Unauthorized"}}"#,
            "access",
        ),
        (
            "codex",
            r#"{"type":"turn.failed","error":{"message":"Login session expired"}}"#,
            "access",
        ),
        (
            "codex",
            r#"{"type":"turn.failed","error":{"message":"Codex ran out of room in the model's context window."}}"#,
            "context",
        ),
        (
            "codex",
            r#"{"type":"turn.failed","error":{"message":"API error: 503. Try later."}}"#,
            "unavailable",
        ),
        (
            "codex",
            r#"{"type":"turn.failed","error":{"code":"ECONNREFUSED"}}"#,
            "network",
        ),
        (
            "agy",
            r#"{"event":"result","result":{"status":"ERROR","error":{"status":"UNAUTHENTICATED"}}}"#,
            "access",
        ),
        (
            "agy",
            r#"{"event":"error","error":{"code":"UNAVAILABLE"}}
{"event":"result","result":{"status":"ERROR"}}"#,
            "unavailable",
        ),
        (
            "cursor",
            r#"{"type":"error","error":{"statusCode":503}}
{"type":"result","is_error":true,"result":"Failed"}"#,
            "unavailable",
        ),
        (
            "copilot",
            r#"{"type":"session.error","data":{"errorType":"rate_limit"}}
{"type":"result","exitCode":1}"#,
            "capacity",
        ),
    ] {
        let fake = tools(vendor);
        fake.set("stdout", line);
        let failed = fake
            .super_code(&["run", "--purpose", &format!("ask-{vendor}"), "task"])
            .assert()
            .code(1);
        let stream = events(&String::from_utf8_lossy(&failed.get_output().stdout));
        for outcome in [only(&stream, "result"), &fake.record("1")] {
            assert_eq!(outcome["interruption"], reason, "{line}");
            assert_eq!(outcome["status"], "failed");
        }
    }
}

#[test]
fn bare_provider_errors_only_pause_unsuccessful_calls() {
    let envelope = r#"{"error":{"code":429},"request_id":"a"}"#;
    for (body, exit, paused) in [
        (envelope, "1", true),
        (envelope, "0", false),
        (r#"{"type":"tool_result","error":{"code":429}}"#, "1", false),
    ] {
        let fake = tools("codex");
        fake.set("stdout", body);
        fake.set("exit", exit);
        fake.super_code(&["run", "--purpose", "ask-codex", "task"])
            .assert()
            .code(if exit == "0" { 0 } else { 1 });
        let reason = fake.record("1")["interruption"].clone();
        if paused {
            assert_eq!(reason, "capacity");
        } else {
            assert!(reason.is_null(), "{body} gave {reason}");
        }
    }
}

#[test]
fn retry_after_failed_startup_uses_the_original_session_on_every_cli() {
    for (vendor, body) in [
        (
            "codex",
            r#"{"type":"thread.started","thread_id":"temporary"}
{"type":"turn.failed","thread_id":"temporary","error":{"status":403}}"#,
        ),
        (
            "claude",
            r#"{"type":"system","subtype":"init","session_id":"temporary"}
{"type":"result","session_id":"temporary","is_error":true,"result":"Login session expired. Please log in again."}"#,
        ),
        (
            "agy",
            r#"{"event":"init","conversation_id":"temporary"}
{"event":"result","result":{"status":"ERROR","conversation_id":"temporary","error":{"code":"PERMISSION_DENIED"}}}"#,
        ),
        (
            "cursor",
            r#"{"type":"system","subtype":"init","session_id":"temporary"}
{"type":"result","session_id":"temporary","subtype":"error","error":{"code":"INVALID_API_KEY"}}"#,
        ),
        (
            "copilot",
            r#"{"type":"session.start","data":{"sessionId":"temporary"}}
{"type":"result","sessionId":"temporary","exitCode":1,"error":{"code":"401"}}"#,
        ),
    ] {
        let fake = tools(vendor);
        fake.stdout_of(&["run", "--purpose", &format!("ask-{vendor}"), "task"]);
        let first = fake.record("1");
        fake.set("stdout-2", body);
        fake.refused(&["run", "--resume", "1", "continue"], 1);
        let failed = fake.record("2");
        assert_eq!(failed["interruption"], "access", "{vendor}");
        assert_eq!(failed["session_id"], first["session_id"], "{vendor}");
        fake.stdout_of(&["run", "--resume", "2", "finish"]);
        let args = fake.call(3).0;
        let id = first["session_id"].as_str().unwrap();
        assert!(
            args.iter()
                .any(|arg| arg == id || arg == &format!("--resume={id}")),
            "{args:?}"
        );
        let third = fake.record("3");
        assert_eq!(third["resumed_from"], 2);
        assert_eq!(third["cwd"], first["cwd"]);
        assert_eq!(third["session_id"], first["session_id"]);
    }
}

#[test]
fn lost_transcripts_are_distinct_from_busy_sessions_or_unrelated_missing_resources() {
    for (message, expired) in [
        ("Session not found.", true),
        ("No conversation found with session ID: previous", true),
        ("No rollout found for thread id previous", true),
        ("conversation_not_found", true),
        ("HTTP 404 Not Found", false),
        ("Session held by background process", false),
        ("Unexpected response with 403 tokens", false),
        ("Context window initialized successfully", false),
        ("Model not found", false),
        ("database", false),
        ("store_lost", false),
        ("stopped", false),
    ] {
        let fake = tools("codex");
        fake.set("stdout", "");
        fake.set("stderr", message);
        fake.set("exit", "1");
        fake.refused(&["run", "--purpose", "ask-codex", "task"], 1);
        let reason = fake.record("1")["interruption"].clone();
        if expired {
            assert_eq!(reason, "session_expired", "{message}");
        } else {
            assert!(reason.is_null(), "{message} gave {reason}");
        }
    }
}

#[test]
fn malformed_session_ids_never_select_an_unrelated_conversation() {
    let fake = tools("codex");
    fake.set(
        "stdout-1",
        r#"{"type":"thread.started","thread_id":"--last"}
{"type":"thread.started","thread_id":"hidden\nflag"}
{"type":"turn.failed","error":{"code":429}}"#,
    );
    fake.refused(&["run", "--purpose", "ask-codex", "task"], 1);
    assert!(fake.record("1")["session_id"].is_null());
    fake.stdout_of(&["run", "--resume", "1", "finish"]);
    assert_eq!(fake.record("2")["resumed_from"], 1);
    assert!(
        !fake
            .call(2)
            .0
            .iter()
            .any(|arg| arg == "resume" || arg == "--last")
    );
}

#[test]
fn successful_retries_and_native_children_cannot_report_a_spurious_pause() {
    for (vendor, body) in [
        (
            "claude",
            r#"{"type":"system","subtype":"init","session_id":"parent"}
{"type":"result","result":"Session not found.","session_id":"parent","is_error":false}
{"type":"assistant","session_id":"child","agent_id":"worker","error":"authentication_failed","message":{"content":[]}}"#,
        ),
        (
            "codex",
            r#"{"type":"thread.started","thread_id":"parent"}
{"type":"item.completed","item":{"type":"collab_tool_call","id":"a","receiver_thread_ids":["child"]}}
{"type":"turn.completed"}
{"type":"turn.failed","thread_id":"child","error":{"code":401}}"#,
        ),
        (
            "cursor",
            r#"{"type":"error","session_id":"parent","error":{"statusCode":503}}
{"type":"result","session_id":"parent","is_error":false,"result":"Authentication failed in this fixture."}"#,
        ),
        (
            "agy",
            r#"{"event":"error","error":{"code":"UNAVAILABLE"}}
{"event":"result","result":{"status":"SUCCESS","conversation_id":"parent","response":"HTTP 503"}}"#,
        ),
        (
            "copilot",
            r#"{"type":"session.error","data":{"errorType":"rate_limit"}}
{"type":"result","sessionId":"parent","exitCode":0}"#,
        ),
    ] {
        let fake = tools(vendor);
        fake.set("stdout", body);
        fake.stdout_of(&["run", "--purpose", &format!("ask-{vendor}"), "task"]);
        let run = fake.record("1");
        assert_eq!(run["session_id"], "parent", "{vendor}");
        assert!(run["interruption"].is_null(), "{vendor}");
    }
}
