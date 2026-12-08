//! Tests of the run store: what a run leaves behind, how `runs`, `show` and
//! `follow` read it, and that a stopped or killed run still has its record.

use std::fs;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::support::{Fake, events, only, types};

const RUN_CLAUDE: [&str; 8] = [
    "run",
    "--purpose",
    "ask-claude",
    "--model",
    "haiku",
    "--effort",
    "low",
    "the prompt\nof two lines",
];

#[test]
fn show_prints_the_record_with_summary_and_final_message_first() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.stdout_of(&RUN_CLAUDE);

    let record = fake.stdout_of(&["show", "1"]);

    let lines: Vec<&str> = record.lines().collect();
    assert!(
        lines[0].starts_with(
            "purpose=ask-claude label=- run=1 status=completed vendor=claude model=haiku effort=low started_at=20"
        ),
        "{record}"
    );
    assert!(
        lines[0].ends_with("session_id=00000000-0000-4000-8000-000000000101"),
        "{record}"
    );
    assert_eq!(lines[1], "final_message=done");
    assert!(lines[2].starts_with("exit_code=0 ended_at=20"), "{record}");
    assert!(
        lines[2].ends_with("model_reported=claude-haiku-5-5 resumed_from=-"),
        "{record}"
    );
    assert!(
        lines[3].starts_with("tokens_input=6 tokens_output="),
        "{record}"
    );
    assert_eq!(
        lines[4],
        "config=default config_file=config-default.yaml overridden=- skills=- skills_version=- skills_read=-"
    );
    assert_eq!(lines[5], "inexact=-");
    assert_eq!(lines[6], format!("cwd={}", fake.work().display()));
    assert_eq!(
        lines[7],
        "command=\"claude -p --output-format stream-json --verbose \
         --dangerously-skip-permissions --model haiku --effort low\""
    );
    assert_eq!(lines[8], "prompt=\"the prompt\\nof two lines\"");
    assert_eq!(lines.len(), 9);
}

#[test]
fn show_json_holds_every_recorded_fact_of_the_run() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.stdout_of(&RUN_CLAUDE);

    let record: Value = serde_json::from_str(&fake.stdout_of(&["show", "--json"])).expect("json");

    assert_eq!(record["run"], 1);
    assert_eq!(record["vendor"], "claude");
    assert_eq!(record["model"], "haiku");
    assert_eq!(record["effort"], "low");
    assert_eq!(record["prompt"], "the prompt\nof two lines");
    assert_eq!(record["cwd"], fake.work().display().to_string());
    assert_eq!(record["command"][0], "claude");
    assert_eq!(record["status"], "completed");
    assert_eq!(record["exit_code"], 0);
    assert_eq!(record["session_id"], "00000000-0000-4000-8000-000000000101");
    assert_eq!(record["final_message"], "done");
    assert!(record["cost_usd"].is_f64());
    assert!(record["tokens_cache_read"].is_u64());
    assert!(record["duration_ms"].is_u64());
    assert!(
        record["started_at"].as_str().expect("start") <= record["ended_at"].as_str().expect("end")
    );
}

#[test]
fn stored_events_are_the_printed_stream_and_raw_lines_are_the_vendors_own() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.set("stderr", "a warning of the vendor\n");

    let printed = fake.stdout_of(&RUN_CLAUDE);

    assert_eq!(fake.stdout_of(&["show", "1", "--events"]), printed);
    assert_eq!(fake.stdout_of(&["follow", "1"]), printed);
    let raw = events(&fake.stdout_of(&["show", "1", "--raw"]));
    let fixture =
        fs::read_to_string(crate::support::fixture_path("claude_tool.jsonl")).expect("fixture");
    let stdout_lines: Vec<&str> = raw
        .iter()
        .filter(|line| line["stream"] == "stdout")
        .map(|line| line["line"].as_str().expect("line"))
        .collect();
    assert_eq!(stdout_lines, fixture.lines().collect::<Vec<&str>>());
    assert!(
        raw.iter()
            .any(|line| line["stream"] == "stderr" && line["line"] == "a warning of the vendor")
    );
}

#[test]
fn runs_lists_newest_first_and_filters_by_vendor_and_status() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.install("codex");
    fake.stdout_of(&RUN_CLAUDE);
    fake.set("exit", "3");
    fake.super_code(&["run", "--purpose", "ask-codex", "x"])
        .assert()
        .failure();

    let all = fake.stdout_of(&["runs"]);
    let failed = fake.stdout_of(&["runs", "--status", "failed"]);
    let claude = fake.stdout_of(&["runs", "--vendor", "claude", "--limit", "5"]);

    let all: Vec<&str> = all.lines().collect();
    assert_eq!(all.len(), 2);
    assert!(
        all[0].starts_with("purpose=ask-codex label=- run=2 status=failed vendor=codex model=gpt-5.6-luna effort=low "),
        "{all:?}"
    );
    assert!(
        all[1].starts_with("purpose=ask-claude label=- run=1 status=completed vendor=claude "),
        "{all:?}"
    );
    assert_eq!(failed.lines().count(), 1);
    assert!(failed.contains(" run=2 "));
    assert!(claude.contains(" run=1 "));
}

#[test]
fn the_store_is_a_git_ignored_folder_under_the_current_directory_by_default() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");

    fake.super_code(&RUN_CLAUDE)
        .env_remove("SUPER_CODE_STORE")
        .assert()
        .success();

    let store = fake.work().join(".super-code");
    assert!(store.join("runs.db").is_file());
    assert_eq!(
        fs::read_to_string(store.join(".gitignore")).expect("gitignore"),
        "*\n!.gitignore\n!config-*.yaml\n"
    );
}

#[test]
fn show_and_follow_name_a_run_that_is_not_recorded() {
    let fake = Fake::without_vendor();

    let empty = fake.super_code(&["show"]).assert().failure().code(1);
    let missing = fake.super_code(&["follow", "7"]).assert().failure().code(1);

    let empty = crate::support::stderr_of(empty.get_output());
    assert!(
        empty.starts_with("error: no run is recorded in "),
        "{empty}"
    );
    let missing = crate::support::stderr_of(missing.get_output());
    assert!(missing.starts_with("error: run 7 is not in "), "{missing}");
}

#[test]
fn a_run_that_passes_its_timeout_is_stopped_and_recorded_as_killed() {
    let hanging = || {
        let fake = Fake::replaying("codex", "codex_tool.jsonl");
        fake.set("sleep", "900");
        fake
    };
    let started = Instant::now();

    // The vendor wrote all it had to say, then hung until the timeout.
    let (fake, output) = crate::support::timed_out(&hanging, "ask-codex", &|_, stream| {
        stream.contains("\"final_message\":\"done\"")
    });

    assert_eq!(output.status.code(), Some(1));
    assert!(
        started.elapsed() < Duration::from_secs(300),
        "the vendor was not stopped"
    );
    let stream = String::from_utf8(output.stdout).expect("utf8 stdout");
    let events = events(&stream);
    let error = events
        .iter()
        .rfind(|event| event["type"] == "error")
        .expect("an error event");
    let message = error["message"].as_str().expect("a message");
    assert!(
        message.starts_with("the run passed its timeout of ")
            && message.ends_with(" s and was stopped"),
        "{message}"
    );
    let result = only(&events, "result");
    assert_eq!(result["status"], "killed");
    assert_eq!(result["final_message"], "done");
    assert_eq!(result["session_id"], "00000000-0000-4000-8000-000000000103");
    assert!(
        fake.stdout_of(&["runs"])
            .starts_with("purpose=ask-codex label=- run=1 status=killed vendor=codex ")
    );
}

/// Waits until the store shows `expected` at the start of the run list.
fn wait_for_runs(fake: &Fake, expected: &str) {
    let deadline = Instant::now() + Duration::from_secs(300);
    while Instant::now() < deadline {
        let listed = fake.super_code(&["runs"]).output().expect("run super-code");
        if String::from_utf8_lossy(&listed.stdout).starts_with(expected) {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    panic!("the store never showed `{expected}`");
}

#[test]
fn a_run_whose_recorder_is_killed_outright_keeps_its_row_events_and_session() {
    let fake = Fake::replaying("codex", "codex_tool.jsonl");
    fake.set("sleep", "900");
    let mut recorder = fake.spawn_super_code(&[
        "run",
        "--purpose",
        "ask-codex",
        "--model",
        "gpt-5.6-luna",
        "x",
    ]);
    wait_for_runs(
        &fake,
        "purpose=ask-codex label=- run=1 status=running vendor=codex model=gpt-5.6-luna ",
    );
    // The fake has written its whole stream once the last text is stored.
    let deadline = Instant::now() + Duration::from_secs(300);
    while !fake
        .stdout_of(&["show", "1", "--events"])
        .contains("\"done\"")
    {
        assert!(
            Instant::now() < deadline,
            "the events never reached the store"
        );
        thread::sleep(Duration::from_millis(50));
    }

    recorder.kill().expect("kill super-code");
    recorder.wait().expect("reap super-code");

    let record: Value =
        serde_json::from_str(&fake.stdout_of(&["show", "1", "--json"])).expect("json");
    assert_eq!(record["status"], "killed");
    assert_eq!(record["session_id"], "00000000-0000-4000-8000-000000000103");
    assert_eq!(record["ended_at"], Value::Null);
    let stored = events(&fake.stdout_of(&["show", "1", "--events"]));
    assert_eq!(
        types(&stored),
        [
            "started",
            "session",
            "text",
            "tool_call",
            "tool_result",
            "text"
        ]
    );
    assert_eq!(fake.stdout_of(&["follow", "1"]).lines().count(), 6);
}

#[test]
fn a_terminate_signal_stops_the_vendor_and_closes_the_run_as_killed() {
    let fake = Fake::replaying("codex", "codex_tool.jsonl");
    fake.set("sleep", "900");
    let mut recorder = fake.spawn_super_code(&["run", "--purpose", "ask-codex", "x"]);
    wait_for_runs(&fake, "purpose=ask-codex label=- run=1 status=running ");
    let started = Instant::now();

    let signalled = std::process::Command::new("kill")
        .args(["-s", "TERM", &recorder.id().to_string()])
        .status()
        .expect("send the signal");
    assert!(signalled.success());
    let exit = recorder.wait().expect("reap super-code");

    assert_eq!(exit.code(), Some(1));
    assert!(
        started.elapsed() < Duration::from_secs(120),
        "the vendor was not stopped"
    );
    let record: Value =
        serde_json::from_str(&fake.stdout_of(&["show", "1", "--json"])).expect("json");
    assert_eq!(record["status"], "killed");
    assert!(record["ended_at"].is_string());
    let stored = events(&fake.stdout_of(&["show", "1", "--events"]));
    let error = stored
        .iter()
        .rfind(|event| event["type"] == "error")
        .expect("an error event");
    assert_eq!(
        error["message"],
        "super-code was interrupted and stopped the vendor"
    );
    assert_eq!(only(&stored, "result")["status"], "killed");
}

#[test]
fn follow_prints_a_live_run_to_its_end() {
    let fake = Fake::replaying("codex", "codex_tool.jsonl");
    fake.set("sleep", "2");
    let mut recorder = fake.spawn_super_code(&["run", "--purpose", "ask-codex", "x"]);
    // Live or just ended: `follow` prints either to its end.
    wait_for_runs(&fake, "purpose=ask-codex label=- run=1 ");

    let followed = fake.stdout_of(&["follow"]);

    recorder.wait().expect("reap super-code");
    let followed = events(&followed);
    assert_eq!(types(&followed).first(), Some(&"started"));
    assert_eq!(only(&followed, "result")["status"], "completed");
    assert_eq!(followed.len(), 7);
}
