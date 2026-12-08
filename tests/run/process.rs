//! Tests what becomes of the processes a vendor starts: a tool that ignores the
//! request to end, and a tool the vendor leaves behind with its output still open, to
//! support runs that are stopped or end so that no process works on unwatched and no
//! run waits for one that will never write.

use std::time::{Duration, Instant};

use crate::support::{Fake, events, only};

/// True while process `pid` exists.
fn is_alive(pid: &str) -> bool {
    std::process::Command::new("kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn kill(pid: &str) {
    let _ = std::process::Command::new("kill")
        .args(["-9", pid])
        .stderr(std::process::Stdio::null())
        .status();
}

#[test]
fn a_tool_that_ignores_the_request_to_end_is_killed_with_a_stopped_run() {
    let with_a_tool = || {
        let fake = Fake::replaying("codex", "codex_tool.jsonl");
        // The vendor ends at once when asked; the tool it started does not.
        fake.set(
            "act",
            "(trap '' TERM; sleep 900) >/dev/null 2>&1 &\necho $! > \"$FAKE_STATE/tool\"\n",
        );
        fake.set("sleep", "900");
        fake
    };

    let (fake, output) = crate::support::timed_out(&with_a_tool, "ask-codex", &|fake, _| {
        fake.path("state/tool").is_file()
    });

    assert_eq!(output.status.code(), Some(1));
    let pid = std::fs::read_to_string(fake.path("state/tool")).expect("the tool's pid");
    let survived = is_alive(pid.trim());
    kill(pid.trim());
    assert!(!survived, "the tool outlived the run that was stopped");
}

#[test]
fn a_run_ends_when_its_vendor_ends_though_a_tool_holds_its_output_open() {
    let fake = Fake::replaying("codex", "codex_tool.jsonl");
    // The tool inherits the vendor's stdout and stderr and never writes.
    fake.set("act", "sleep 600 &\necho $! > \"$FAKE_STATE/tool\"\n");
    let started = Instant::now();

    let stream = fake.stdout_of(&["run", "--purpose", "ask-codex", "x"]);

    let waited = started.elapsed();
    let pid = std::fs::read_to_string(fake.path("state/tool")).expect("the tool's pid");
    kill(pid.trim());
    assert!(
        waited < Duration::from_secs(120),
        "the run waited {waited:?}"
    );
    assert_eq!(only(&events(&stream), "result")["status"], "completed");
}

#[test]
fn a_vendor_is_not_told_the_repository_of_a_hook_that_super_code_runs_under() {
    let fake = Fake::replaying("codex", "codex_tool.jsonl");

    fake.super_code(&["run", "--purpose", "ask-codex", "x"])
        .env("GIT_DIR", fake.path("elsewhere/.git"))
        .env("GIT_WORK_TREE", fake.path("elsewhere"))
        .assert()
        .success();

    let environment = fake.environment();
    assert!(
        !environment.contains("GIT_DIR=") && !environment.contains("GIT_WORK_TREE="),
        "the agent's git would act on another repository: {environment}"
    );
}
