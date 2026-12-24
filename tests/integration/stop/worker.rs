//! Provides delayed admission trials, to support master holds so that a
//! previous command cannot start a worker after a fresh release.

use std::fs;
use std::process::{Command, Stdio};

use super::{
    CONFIG, VALIDATION, WAIT, assignment, events, record_new_fakes_in, server, wait_until,
};
use crate::support::{Fake, streams::claude_stream};

fn with_worker() -> Fake {
    let fake = assignment();
    fake.install_super_skills();
    fake.packets("new");
    fake.write_packet("o1", VALIDATION);
    fake.packets("ready");
    fake.set("stdout", &claude_stream("Ready."));
    fake.set(
        "act",
        r#"if [ "$SUPER_CODE_RUN" = 1 ]; then
            super-code run --tier small --skills test-kinds 'Write' > "$FAKE_STATE/worker" 2>&1
            touch "$FAKE_STATE/done"
            while [ -d "$FAKE_STATE" ]; do sleep 0.1; done
        fi"#,
    );
    fake.packets("start");
    wait_until("a nested worker exited", || {
        fake.path("state/done").is_file()
    });
    assert_eq!(fake.calls(), 2, "{}", fake.read_state("worker"));
    assert_eq!(fake.record("2")["status"], "completed");
    fake
}

fn refuse_after_release(fake: &Fake, command: &mut Command) -> String {
    fs::rename(fake.path("bin/super-skills"), fake.path("bin/library")).unwrap();
    fake.set("hold", "");
    fake.install_script(
        "super-skills",
        r#"#!/bin/sh
touch "$FAKE_STATE/preparing"
while [ -f "$FAKE_STATE/hold" ]; do sleep 0.05; done
exec library "$@"
"#,
    );
    let waiting = command
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_until("worker preparing its skills", || {
        fake.path("state/preparing").is_file()
    });
    fake.stdout_of(&["master", "stop", "1"]);
    fake.stdout_of(&["master", "resume", "1", "--release-stop"]);
    fake.release();
    let result = waiting.wait_with_output().unwrap();
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success(), "{error}");
    assert!(error.contains("predates a master stop"), "{error}");
    assert_eq!(fake.calls(), 2);
    assert_eq!(events(&fake.stdout_of(&["sessions", "1"])).len(), 2);
    error.into_owned()
}

#[test]
fn a_worker_resume_preparing_its_skills_cannot_outlive_the_master_hold() {
    for url in [None, server().map(|s| s.new_database("delayed_worker"))] {
        record_new_fakes_in(url.as_deref());
        let fake = with_worker();
        record_new_fakes_in(None);
        let mut resume = fake.command(&["run", "--resume", "2", "--fresh", "Continue"]);
        refuse_after_release(&fake, &mut resume);
        // The next deliberate owner launch still works, in the same checkout.
        assert!(fake.stdout_of(WAIT).contains("status=paused"));
        let restarted = fake.start_job();
        assert_eq!(restarted[0].0, 3);
        assert_eq!(fake.calls(), 3);
    }
}

#[test]
fn a_released_master_can_continue_an_existing_worker_but_cannot_replace_it() {
    for url in [None, server().map(|s| s.new_database("released_worker"))] {
        record_new_fakes_in(url.as_deref());
        let fake = with_worker();
        record_new_fakes_in(None);
        let original = fake.record("2");
        let cwd = original["cwd"].as_str().unwrap();
        let resume = ["run", "--resume", "2", "--fresh", "Continue"];
        fake.stdout_of(&["master", "stop", "1"]);
        fake.rejects(&resume, "master paused");
        fake.stdout_of(&["master", "resume", "1", "--release-stop"]);
        let replacement = ["run", "--tier", "small", "--cwd", cwd, "Replace"];
        crate::support::rejected(fake.in_packet("o1", &replacement), "run 1 paused");
        fake.stdout_of(&resume);
        let continued = fake.record("3");
        assert_eq!(continued["resumed_from"], 2);
        assert_eq!(continued["cwd"], cwd);
        assert_eq!(continued["status"], "completed");
        assert_eq!(fake.calls(), 3);
        // Continuing the worker does not collect or approve the owner's work.
        assert!(fake.stdout_of(WAIT).contains("status=paused"));
    }
}

#[test]
fn a_delayed_prompt_check_shares_its_workers_original_generation() {
    let fake = with_worker();
    fake.write_config(
        "prompt",
        "default: {base: {checks: {goal: [major, 'Goal?']}}}\nvendors: {}",
    );
    let mut worker = fake.command(&["run", "--tier", "small", "--skills", "test-kinds", "Check"]);
    worker
        .env("SUPER_CODE_JOB", "1")
        .env("SUPER_CODE_PACKET", fake.job_file("o1"));
    let error = refuse_after_release(&fake, &mut worker);
    assert!(error.contains("delegated prompt check failed"), "{error}");
}

#[test]
fn a_failed_skill_lookup_from_an_old_command_cannot_halt_resumed_work() {
    for url in [None, server().map(|s| s.new_database("delayed_halt"))] {
        record_new_fakes_in(url.as_deref());
        let fake = with_worker();
        record_new_fakes_in(None);
        fake.install_script("super-skills", "#!/bin/sh\nexit 1\n");
        let args = ["run", "--resume", "2", "--fresh", "Continue"];
        refuse_after_release(&fake, &mut fake.command(&args));
        assert!(fake.stdout_of(&["halt", "show"]).is_empty());

        // A fresh request must still report the very same failure.
        let failure = fake.refused(&args, 3);
        assert!(failure.contains("skills-failed"), "{failure}");
        let halt = fake.stdout_of(&["halt", "show"]);
        assert_eq!(halt.matches("halt=skills-failed").count(), 1, "{halt}");
    }
}

#[test]
fn failed_lead_preparation_collects_the_skill_helpers_before_returning() {
    use rustix::process::{Pid, test_kill_process};

    let fake = assignment();
    fake.write_config(
        "default",
        &format!("{CONFIG}code-lead: {{ vendor: claude, model: sonnet, effort: high, skills: [test-kinds] }}\n"),
    );
    fake.install_script(
        "super-skills",
        r#"#!/bin/sh
while test -d "$FAKE_STATE"; do sleep 0.1; done </dev/null >/dev/null 2>&1 &
echo "$!" > "$FAKE_STATE/helper"
exit 1
"#,
    );
    let failed = fake.command(&["master", "launch", "1"]).output().unwrap();
    assert!(!failed.status.success());
    assert_eq!(fake.calls(), 0);
    let helper = Pid::from_raw(fake.read_state("helper").trim().parse().unwrap()).unwrap();
    wait_until("the failed launch releases its helper", || {
        test_kill_process(helper) == Err(rustix::io::Errno::SRCH)
    });
    assert!(fake.stdout_of(&["sessions", "1"]).is_empty());
}
