//! Provides end-to-end tests of timeouts, signals and halts, to support stopping
//! a run so that its tools stop too and its record survives.

mod validation;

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

#[test]
fn closing_both_output_pipes_does_not_cancel_the_deadline() {
    let fake = codex();
    fake.install_script(
        "codex",
        "#!/bin/sh\ncat >/dev/null\nexec >/dev/null 2>&1\nsleep 4\n",
    );
    fake.refused(
        &["run", "--purpose", "ask-codex", "--timeout", "1", "task"],
        1,
    );
    assert_eq!(fake.record("1")["status"], "killed");
    assert!(fake.stdout_of(EVENTS).contains("passed its timeout"));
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
    assert!(!signal(pid, "-0"), "tool {pid} outlived its run");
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
    assert_eq!(fake.record("1")["status"], "running");
    fake.rejects(&["run", "--resume", "1", "do not race"], "is active");
    fake.release();
    wait_until("orphaned vendor exits", || {
        fake.record("1")["status"] == "killed"
    });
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
fn losing_a_worker_recorder_does_not_reopen_the_tree_under_a_live_vendor() {
    for database in [
        None,
        crate::support::database::server().map(|s| s.new_database("orphan")),
    ] {
        crate::support::database::record_new_fakes_in(database.as_deref());
        let fake = crate::support::job::ready(crate::support::job::VALIDATION);
        crate::support::database::record_new_fakes_in(None);
        crate::support::job::commit_base(&fake);
        let work = fake.start_job();
        let (owner, tree) = &work[0];
        let packet = fake.job_file("o1");
        let env = [
            ("SUPER_CODE_PACKET", packet.to_str().unwrap()),
            ("SUPER_CODE_RUN", &owner.to_string()),
        ];
        fake.set("hold", "");
        fake.set("act", "echo draft > progress");
        fake.set(
            "stdout-3",
            r#"{"type":"result","session_id":"still-writing","result":"draft"}
"#,
        );
        let command = [
            "run",
            "--tier",
            "standard",
            "--cwd",
            tree.to_str().unwrap(),
            "work",
        ];
        let mut recorder = fake.spawn_with(&command, &env);
        let sessions = || fake.stdout_of(&["sessions", "1"]);
        wait_until("worker session opens", || {
            sessions().contains("still-writing")
        });
        recorder.kill().unwrap();
        recorder.wait().unwrap();
        fake.rejects(&["packets", "wait", "1", "--timeout", "0"], "still at work");
        let mut rival = fake.super_code(&command);
        rival.envs(env);
        crate::support::rejected(rival, "writes in");
        fake.release();
        let waited = fake.stdout_of(&["packets", "wait", "1", "--timeout", "30"]);
        assert!(
            waited.contains("still-writing") && waited.contains("killed"),
            "{waited}"
        );
        let next = fake.start_job();
        assert_eq!(next[0].1, *tree);
        assert!(fake.read_job("o1/prompt.md").contains("still-writing"));
        assert_eq!(
            std::fs::read_to_string(tree.join("progress")).unwrap(),
            "draft\n"
        );
    }
}

#[test]
fn the_vendor_status_wins_even_if_a_tool_keeps_stdout_open() {
    let fake = codex();
    fake.set(
        "act",
        "sleep 600 &\necho $! > \"$FAKE_STATE/tool\"\nkill -9 $PPID\n",
    );
    fake.refused(RUN, 1);
    assert!(!signal(fake.read_state("tool").trim(), "-0"));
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
    assert!(!signal(fake.read_state("tool").trim(), "-0"));
    assert!(start.elapsed().as_secs() < 15);
    assert_eq!(only(&stream, "result")["status"], "completed");
    let env = fake.environment();
    assert!(!env.contains("GIT_DIR=") && !env.contains("GIT_WORK_TREE="));
}

#[test]
fn a_vendor_exit_does_not_release_the_run_under_a_silent_tool() {
    let fake = codex();
    fake.set(
        "act",
        r#"(
    trap 'touch "$FAKE_STATE/stopping"' TERM
    touch "$FAKE_STATE/started"
    while [ -d "$FAKE_STATE" ]; do sleep 0.05; done
) </dev/null >/dev/null 2>&1 &
echo $! > "$FAKE_STATE/tool"
until test -f "$FAKE_STATE/started"; do sleep 0.01; done"#,
    );
    let mut recorder = fake.spawn_super_code(RUN);
    wait_until("tool receives TERM", || {
        assert!(recorder.try_wait().unwrap().is_none());
        fake.path("state/stopping").is_file()
    });
    assert_eq!(fake.record("1")["status"], "running");
    fake.rejects(&["run", "--resume", "1", "do not race"], "is active");
    assert!(recorder.wait().unwrap().success());
    assert!(!signal(fake.read_state("tool").trim(), "-0"));
    let record = fake.record("1");
    assert_eq!(record["status"], "completed");
    assert_eq!(record["final_message"], "done");
    assert_eq!(record["exit_code"], 0);
}

#[test]
fn a_missing_kill_utility_cannot_make_a_live_vendor_look_abandoned() {
    let fake = codex();
    fake.set("hold", "");
    let mut child = fake.spawn_super_code(RUN);
    wait_until("vendor starts", || fake.path("state/pids").exists());
    fake.install_script("kill", "#!/bin/sh\nexit 127\n");
    let status = fake.record("1")["status"].clone();
    fake.release();
    assert!(child.wait().unwrap().success());
    assert_eq!(status, "running");
    assert_eq!(fake.record("1")["status"], "completed");
}

#[test]
fn a_terminating_vendor_can_flush_more_than_one_pipe_before_it_stops() {
    let prepare = || {
        let fake = codex();
        let last = fake.read_state("stdout");
        fake.set(
            "flush",
            &format!("{}\n{}", "x".repeat(300_000), last.trim_end()),
        );
        fake.install_script(
            "codex",
            r#"#!/bin/sh
cat >/dev/null
report=$(cat "$FAKE_STATE/flush")
trap 'printf "%s\n" "$report"; exit 143' TERM
echo ready > "$FAKE_STATE/ready"
while :; do sleep 0.05; done
"#,
        );
        fake
    };
    // Only startup may be retried. Once the handler is armed, losing any
    // of the final report must fail the test.
    let (fake, output) = timed_out(&prepare, "ask-codex", &|fake, _| {
        fake.path("state/ready").is_file()
    });
    assert_eq!(output.status.code(), Some(1));
    let run = fake.record("1");
    assert_eq!(run["status"], "killed");
    assert_eq!(run["interruption"], "timeout");
    assert_eq!(run["session_id"], SESSION);
    assert_eq!(run["final_message"], "done");
    assert_eq!(run["tokens_output"], 100);
}

#[test]
fn a_slow_reader_cannot_erase_buffered_lines_after_the_agent_exits() {
    let fake = codex();
    let progress = serde_json::json!({
        "type":"item.completed",
        "item":{"id":"long","type":"agent_message","text":"x".repeat(1_200_000)}
    });
    let last = fake.read_state("stdout");
    fake.set(
        "stdout",
        &format!(
            "{}{progress}\n{}{last}",
            "\n".repeat(480),
            "\n".repeat(1200)
        ),
    );
    let child = fake.command(RUN).stdout(Stdio::piped()).spawn().unwrap();
    wait_until("vendor starts", || fake.path("state/pids").exists());
    let pid = fake.read_state("pids");
    let start = Instant::now();
    while signal(pid.trim(), "-0") && start.elapsed().as_secs() < 3 {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // The consumer holds up the recorder for longer than the drain
    // interval for a tool which inherited the vendor's pipe.
    std::thread::sleep(std::time::Duration::from_millis(1200));
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let run = fake.record("1");
    assert_eq!(run["session_id"], SESSION);
    assert_eq!(run["final_message"], "done");
    assert_eq!(run["tokens_output"], 100);
}

#[test]
fn a_chatty_inherited_pipe_cannot_outlive_the_vendor_or_erase_its_report() {
    let fake = codex();
    fake.set(
        "act",
        r#"(while true; do echo 'background' >&2; sleep 0.01; done) &
echo $! > "$FAKE_STATE/tool""#,
    );
    let mut command = fake.super_code(RUN);
    command.args(["--timeout", "6"]);
    let output = command.output().unwrap();
    assert!(!signal(fake.read_state("tool").trim(), "-0"));
    let run = fake.record("1");
    assert_eq!(run["status"], "completed", "{output:?}");
    assert_eq!(run["session_id"], SESSION);
    assert_eq!(run["final_message"], "done");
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
