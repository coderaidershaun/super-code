//! Provides end-to-end tests of timeouts, signals and halts, to support stopping
//! a run so that its tools stop too and its record survives.

use std::process::{Command, Stdio};
use std::time::Instant;

use crate::support::{Fake, events, listed_runs, only, timed_out, types, wait_until};

const RUN: &[&str] = &["run", "--purpose", "ask-codex", "x"];
const SESSION: &str = "00000000-0000-4000-8000-000000000103";
const EVENTS: &[&str] = &["show", "1", "--events"];
const FAULT: &str = "the config names a model that is gone";
const RAISE: &[&str] = &["halt", "raise", "config-broken", FAULT];
const HALT: &str = "super-code HALT: config-broken: the config names a model that is gone\n";

fn codex() -> Fake {
    Fake::replaying("codex", "codex_tool.jsonl")
}

fn signal(pid: &str, flag: &str) -> bool {
    let mut kill = Command::new("kill");
    kill.args([flag, pid]).stderr(Stdio::null());
    kill.status().unwrap().success()
}

#[test]
fn timeout_kills_a_tool_that_ignores_term_and_preserves_the_last_result() {
    let hanging = || {
        let fake = codex();
        let act = "(trap '' TERM; sleep 900) >/dev/null 2>&1 &\necho $! > \"$FAKE_STATE/tool\"\n";
        fake.set("act", act);
        fake.set("sleep", "900");
        fake
    };
    let start = Instant::now();
    let (fake, output) = timed_out(&hanging, "ask-codex", &|fake, stream| {
        fake.path("state/tool").is_file() && stream.contains("\"final_message\":\"done\"")
    });
    let tool = fake.read_state("tool");
    let pid = tool.trim();
    if signal(pid, "-0") {
        signal(pid, "-9");
        panic!("tool {pid} outlived its run");
    }
    assert_eq!(output.status.code(), Some(1));
    assert!(start.elapsed().as_secs() < 300);
    let stream = events(&String::from_utf8_lossy(&output.stdout));
    let message = only(&stream, "error")["message"].as_str().unwrap();
    assert!(message.starts_with("the run passed its timeout of "));
    assert!(message.ends_with(" s and was stopped"));
    let result = only(&stream, "result");
    assert_eq!(result["status"], "killed");
    assert_eq!(result["final_message"], "done");
    assert_eq!(result["session_id"], SESSION);
    let first = "purpose=ask-codex label=- run=1 status=killed vendor=codex ";
    assert!(listed_runs(&fake).starts_with(first));
}

#[test]
fn a_signal_a_kill_and_a_halt_leave_distinct_records() {
    let held = || {
        let fake = codex();
        fake.set("hold", "");
        let recorder = fake.spawn_super_code(RUN);
        wait_until("vendor started", || fake.calls() == 1);
        assert!(listed_runs(&fake).contains("status=running"));
        (fake, recorder)
    };
    let (fake, mut recorder) = held();
    assert!(signal(&recorder.id().to_string(), "-TERM"));
    assert_eq!(recorder.wait().unwrap().code(), Some(1));
    let record = fake.record("1");
    assert_eq!(record["status"], "killed");
    assert!(record["ended_at"].is_string());
    let stored = events(&fake.stdout_of(EVENTS));
    let reason = "super-code was interrupted and stopped the vendor";
    assert_eq!(only(&stored, "error")["message"], reason);
    assert_eq!(only(&stored, "result")["status"], "killed");

    let (fake, mut recorder) = held();
    let stream = || fake.stdout_of(EVENTS);
    wait_until("whole stream", || stream().contains("\"done\""));
    recorder.kill().unwrap();
    recorder.wait().unwrap();
    fake.release();
    let record = fake.record("1");
    assert_eq!(record["status"], "killed");
    assert_eq!(record["session_id"], SESSION);
    assert!(record["ended_at"].is_null());
    let kept = "started session text tool_call tool_result text";
    assert_eq!(types(&events(&stream())).join(" "), kept);

    let (fake, mut recorder) = held();
    let start = Instant::now();
    assert_eq!(fake.refused(RAISE, 3), HALT);
    assert_eq!(recorder.wait().unwrap().code(), Some(3));
    assert!(start.elapsed().as_secs() < 120);
    assert_eq!(fake.record("1")["status"], "killed");
    let stream = fake.stdout_of(EVENTS);
    assert!(stream.contains("stopped by the halt config-broken"));
}

#[test]
fn the_vendor_status_wins_even_if_a_tool_keeps_stdout_open() {
    let fake = codex();
    fake.set("act", "kill -9 $PPID\n");
    fake.refused(RUN, 1);
    let stream = events(&fake.stdout_of(EVENTS));
    assert_eq!(fake.record("1")["status"], "failed");
    let message = &only(&stream, "error")["message"];
    assert_eq!(message, "`codex` was ended by a signal");

    let fake = codex();
    fake.set("act", "sleep 600 &\necho $! > \"$FAKE_STATE/tool\"\n");
    let start = Instant::now();
    let mut command = fake.super_code(RUN);
    command
        .env("GIT_DIR", fake.path("elsewhere/.git"))
        .env("GIT_WORK_TREE", fake.path("elsewhere"));
    let stream = events(&crate::support::stdout(command));
    signal(fake.read_state("tool").trim(), "-9");
    assert!(start.elapsed().as_secs() < 120);
    assert_eq!(only(&stream, "result")["status"], "completed");
    let env = fake.environment();
    assert!(!env.contains("GIT_DIR=") && !env.contains("GIT_WORK_TREE="));
}

#[test]
fn an_open_halt_blocks_new_work_and_requires_unambiguous_terminal_confirmation() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.write_config("default", crate::support::job::CONFIG);
    fake.refused(&["halt", "raise", "Not A Code", "x"], 2);
    assert!(fake.stdout_of(&["halt", "show", "--all"]).is_empty());
    fake.rejects(&["halt", "clear"], "no halt is open");
    assert_eq!(fake.refused(RAISE, 3), HALT);
    let shown = fake.stdout_of(&["halt", "show"]);
    assert!(shown.starts_with("halt=config-broken message=\"the config names a model"));
    assert!(shown.contains("raised_by_run=- "));
    let watch = fake.stdout_of(&["watch", "--once"]);
    assert!(watch.starts_with("HALT halt=config-broken"));

    let object = r#"{"type":"object"}"#;
    let commands: &[&[&str]] = &[
        &["run", "--purpose", "ask-claude", "x"],
        &["decision", "--prompt", "x", "--format", object],
        &["start", "--vendor", "claude", "x"],
        &["orchestrators", "a brief"],
    ];
    for args in commands {
        assert_eq!(fake.refused(args, 3), HALT, "{args:?}");
    }
    assert_eq!(fake.calls(), 0);
    assert!(listed_runs(&fake).is_empty());
    let denied = "error: the halt was not cleared: only a person at a terminal can clear a halt; run this command in a terminal\n";
    assert_eq!(fake.refused(&["halt", "clear"], 1), denied);
    assert!(fake.stdout_of(&["halt", "show"]).contains("config-broken"));
    let mut raise = fake.super_code(&["halt", "raise", "seen-by-agent", "a step cannot run"]);
    raise.env("SUPER_CODE_RUN", "7").assert().code(3);
    let shown = fake.stdout_of(&["halt", "show"]);
    assert!(shown.contains("raised_by_run=7 "));
    fake.rejects(&["halt", "clear"], "name one: config-broken, seen-by-agent");
    let other = ["halt", "clear", "other"];
    fake.rejects(&other, "no open halt has the code other");
    assert_eq!(fake.refused(&["halt", "clear", "seen-by-agent"], 1), denied);
}
