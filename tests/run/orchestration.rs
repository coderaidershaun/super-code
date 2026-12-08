//! Tests the choice of pattern and the orchestrator's loop: system-1's answers
//! become a pattern and models on the screen, super-code counts rounds on changed
//! work only, steps up, blocks at the cap and stops the request.

use std::fs;

use crate::packets::{VALIDATION, answers, confirmed, written};
use crate::support::{Fake, stderr_of};

fn git(fake: &Fake, args: &[&str]) {
    let status = crate::support::test_git()
        .args(args)
        .current_dir(fake.project_file(""))
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "")
        .output()
        .expect("git runs");
    assert!(status.status.success(), "git {args:?}: {status:?}");
}

/// A job made ready in a git repository with one commit.
fn in_git(validation: &str) -> Fake {
    let fake = confirmed(validation);
    git(&fake, &["init", "-q"]);
    git(&fake, &["add", "-A"]);
    git(&fake, &["commit", "-q", "-m", "base"]);
    fake
}

fn check(fake: &Fake, packet: &str, args: &[&str]) -> (bool, String) {
    let output = fake
        .super_code(&[&["check"], args].concat())
        .env(
            "SUPER_CODE_PACKET",
            fake.project_file(&format!(".super-code/jobs/1/{packet}")),
        )
        .output()
        .expect("super-code runs");
    let text = String::from_utf8_lossy(&output.stdout).into_owned() + &stderr_of(&output);
    (output.status.success(), text)
}

#[test]
fn the_screen_shows_the_pattern_and_models_the_answers_lead_to() {
    let fake = written(VALIDATION);
    fake.set(
        "stdout",
        &answers(&["volume", "checkable", "hard_to_judge"]),
    );

    let screen = fake.stdout_of(&["packets", "ready", "1"]);

    assert!(screen.contains(
        "   pattern: harnessed (volume, checkable, not hard)\n   worker: worker = claude/sonnet/medium; step-up freehand = claude/opus/high\n"
    ), "{screen}");
    let (args, stdin) = fake.call(1);
    assert!(args.contains(&"--json-schema".to_owned()));
    assert!(stdin.contains("- volume: Is the work many small jobs that are alike?"));
    assert!(stdin.contains("<checks>\nversion: 1"));
    let again = fake.stdout_of(&["packets", "ready", "1"]);
    assert_eq!(fake.calls(), 2, "an unchanged packet is not asked again");
    assert_eq!(again, screen);
}

#[test]
fn a_hard_job_starts_on_the_step_up_and_says_so() {
    let fake = written(VALIDATION);
    fake.set("stdout", &answers(&["hard", "checkable"]));

    let screen = fake.stdout_of(&["packets", "ready", "1"]);

    assert!(screen.contains("   pattern: freehand (no reason to change)\n   worker: freehand-hard = claude/fable/high\n   stepped up from the start: hard\n"), "{screen}");
}

#[test]
fn no_answer_from_system_1_halts() {
    let fake = written(VALIDATION);
    fake.set("stdout", "");
    fake.set("exit", "1");

    let assert = fake.super_code(&["packets", "ready", "1"]).assert().code(3);

    let stderr = stderr_of(assert.get_output());
    assert!(
        stderr.contains("\nsuper-code HALT: pattern-decision-failed: o1: no decision: "),
        "{stderr}"
    );
}

#[test]
fn rounds_count_only_changed_work_step_up_at_two_and_block_at_four() {
    // The check leaves a new line in a file each time it runs: what a check
    // writes is not the work, so it must not make a round look new.
    let leaves_a_trace = VALIDATION.replace(
        "run: grep -q hello out.txt",
        "run: date +%s%N >> check.log; grep -q hello out.txt",
    );
    let fake = in_git(&leaves_a_trace);
    let out = fake.project_file("out.txt");

    let mut said = Vec::new();
    for attempt in 1..=4 {
        fs::write(&out, format!("attempt {attempt}\n")).expect("work");
        said.push(check(&fake, "o1", &["run"]).1);
        if attempt == 1 {
            said.push(check(&fake, "o1", &["run"]).1);
        }
    }

    assert!(said[0].contains("· round 1\n"), "{}", said[0]);
    assert!(said[1].contains("Not counted: the work has not changed since round 1.\n"));
    assert!(said[2].contains("Step up: M1 failed 2 rounds in a row. Start the next attempt with purpose freehand-hard.\n"), "{}", said[2]);
    assert!(!said[3].contains("Step up"), "told once: {}", said[3]);
    assert!(
        said[4].contains("M1 is blocked. The request stops."),
        "{}",
        said[4]
    );
    let shown = fake.stdout_of(&["packets", "show", "1"]);
    assert!(
        shown.contains("o1 status=blocked\n   M1 blocked (cli, work): blocked by super-code: failed 4 rounds in a row\n"),
        "{shown}"
    );
    assert!(shown.contains("o2 status=stopped\n"), "{shown}");
    let wait = fake.stdout_of(&["packets", "wait", "1"]);
    assert!(wait.contains("Request 1 stopped: o1 \"Hello file\" cannot meet M1 `out.txt` holds the word hello.\nReason: failed 4 rounds in a row   (by super-code: failed 4 rounds in a row)\nStopped: o2 \"Notes\"."), "{wait}");
}

#[test]
fn a_blocked_must_stops_only_its_packet_when_the_table_says_packet() {
    let fake = written(VALIDATION);
    fake.stdout_of(&["packets", "ready", "1"]);
    let path = fake.project_file(".super-code/config-orchestration.yaml");
    let table = fs::read_to_string(&path).expect("table");
    fs::write(
        &path,
        table.replace("on_block: request", "on_block: packet"),
    )
    .expect("edit");
    fake.stdout_of(&["packets", "ready", "1"]);

    check(&fake, "o1", &["block", "M1", "--reason", "grep is gone"]);

    let shown = fake.stdout_of(&["packets", "show", "1"]);
    assert!(shown.contains("o1 status=blocked\n"), "{shown}");
    assert!(!shown.contains("o2 status=stopped"), "{shown}");
    let (passed, text) = check(&fake, "o2", &["run"]);
    assert!(passed, "{text}");
}

#[test]
fn a_run_for_a_stopped_packet_is_refused() {
    let fake = in_git(VALIDATION);
    fake.stdout_of(&["packets", "stop", "1"]);

    let assert = fake
        .super_code(&["run", "--purpose", "ask-claude", "x"])
        .env(
            "SUPER_CODE_PACKET",
            fake.project_file(".super-code/jobs/1/o2"),
        )
        .assert()
        .code(1);

    assert!(
        stderr_of(assert.get_output())
            .contains("packet o2 of job 1 is stopped; it starts nothing more")
    );
}

#[test]
fn start_runs_each_orchestrator_detached_with_its_packet_and_no_sub_agent_tool() {
    let fake = in_git(VALIDATION);

    let started = fake.stdout_of(&["packets", "start", "1"]);
    let waited = fake.stdout_of(&["packets", "wait", "1", "--timeout", "300"]);

    let lines: Vec<serde_json::Value> = started
        .lines()
        .map(|line| serde_json::from_str(line).expect("json"))
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["packet"], "o1");
    assert!(waited.contains("o1 status=unfinished run="), "{waited}");
    let mut seen_switch = false;
    let mut seen_text = false;
    for call in 1..=fake.calls() {
        let (args, stdin) = fake.call(call);
        seen_switch |= args
            .windows(2)
            .any(|pair| pair == ["--disallowedTools", "Agent,Task"]);
        seen_text |= stdin.contains("Write out.txt with the word hello.\n\n## How this job runs\n");
    }
    assert!(seen_switch && seen_text);
    let binary_folder = assert_cmd::cargo::cargo_bin("super-code");
    let binary_folder = binary_folder
        .parent()
        .expect("a folder")
        .display()
        .to_string();
    assert!(
        fake.environment()
            .contains(&format!("PATH={binary_folder}:")),
        "super-code is first on the orchestrator's PATH"
    );
    let prompt =
        fs::read_to_string(fake.project_file(".super-code/jobs/1/o1/prompt.md")).expect("prompt");
    assert!(prompt.contains("- Worker: `super-code run --purpose freehand --cwd "));
    assert!(prompt.contains("- Step-up: purpose `freehand-hard` (claude, fable, high)."));
}

#[test]
fn stop_ends_the_running_orchestrators_within_seconds() {
    let fake = in_git(VALIDATION);
    fake.set("sleep", "900");
    fake.stdout_of(&["packets", "start", "1"]);

    let stopped = fake.stdout_of(&["packets", "stop", "1"]);
    let waited = fake.stdout_of(&["packets", "wait", "1", "--timeout", "120"]);

    assert_eq!(stopped, "stopped job=1 packets=o1,o2\n");
    assert!(
        waited.contains("Request 1 stopped by the person."),
        "{waited}"
    );
    let started = std::time::Instant::now();
    loop {
        let runs = fake.stdout_of(&["watch", "--once"]);
        if !runs.contains("status=running") {
            break;
        }
        assert!(started.elapsed().as_secs() < 120, "still running: {runs}");
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
}

#[test]
fn only_an_orchestrator_has_its_vendors_sub_agent_tool_turned_off() {
    let fake = Fake::without_vendor();
    fake.install("claude");
    fake.write_config(
        "default",
        "code-orchestration: { vendor: claude, model: haiku, effort: low }\n\
         freehand: { vendor: claude, model: haiku, effort: low }\n",
    );

    fake.super_code(&["run", "--purpose", "code-orchestration", "x"])
        .assert()
        .success();
    let orchestrator = fake.call(1).0;
    fake.super_code(&["run", "--purpose", "freehand", "x"])
        .assert()
        .success();
    let worker = fake.call(2).0;

    let switch = ["--disallowedTools", "Agent,Task"];
    assert!(
        orchestrator.windows(2).any(|pair| pair == switch),
        "{orchestrator:?}"
    );
    assert!(!worker.windows(2).any(|pair| pair == switch), "{worker:?}");
}
