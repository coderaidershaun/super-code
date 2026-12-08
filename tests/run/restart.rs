//! Tests the states of a job around `packets start`: a start that failed half way can
//! be run again once its cause is gone, and the screen and the confirmation are closed
//! once the job has started, to support a job a person can recover so that a fault at
//! the start costs neither the job nor the record of what runs.

use std::fs;

use crate::packets::{VALIDATION, hash_of, written};
use crate::support::{Fake, stderr_of};
use crate::trees::git;

/// A confirmed job in a repository with one commit, and the hash confirmed.
fn confirmed_in_git() -> (Fake, String) {
    let fake = written(VALIDATION);
    let hash = hash_of(&fake.stdout_of(&["packets", "ready", "1"]));
    fake.stdout_of(&["packets", "confirm", "1", "--hash", &hash, "--said", "yes"]);
    git(&fake, &["init", "-q"]);
    fs::write(fake.project_file("kept.txt"), "kept\n").expect("kept");
    git(&fake, &["add", "kept.txt"]);
    git(&fake, &["commit", "-q", "-m", "base"]);
    (fake, hash)
}

#[test]
fn a_start_that_failed_is_run_again_once_its_cause_is_gone() {
    let (fake, _) = confirmed_in_git();
    fs::remove_file(fake.path("bin/claude")).expect("the vendor is not installed");

    let failed = fake.super_code(&["packets", "start", "1"]).assert().code(1);
    fake.install("claude");
    let started = fake.stdout_of(&["packets", "start", "1"]);
    let again = fake.super_code(&["packets", "start", "1"]).assert().code(1);

    assert!(
        stderr_of(failed.get_output()).contains("the orchestrator of o1 did not start"),
        "{}",
        stderr_of(failed.get_output())
    );
    let packets: Vec<&str> = started.lines().collect();
    assert_eq!(packets.len(), 2, "{started}");
    assert!(
        packets[0].starts_with("{\"packet\":\"o1\",\"run\":"),
        "{started}"
    );
    assert!(stderr_of(again.get_output()).contains("it has started already"));
    assert_eq!(fake.stdout_of(&["halt", "show"]), "", "no halt is raised");
}

#[test]
fn ready_and_confirm_are_refused_once_the_job_has_started() {
    let (fake, hash) = confirmed_in_git();
    fake.set("sleep", "20");
    fake.stdout_of(&["packets", "start", "1"]);

    let ready = fake.super_code(&["packets", "ready", "1"]).assert().code(1);
    let confirm = fake
        .super_code(&["packets", "confirm", "1", "--hash", &hash, "--said", "yes"])
        .assert()
        .code(1);
    let shown = fake.stdout_of(&["packets", "show", "1"]);
    fake.stdout_of(&["packets", "stop", "1"]);

    assert!(
        stderr_of(ready.get_output()).contains("it has started"),
        "{}",
        stderr_of(ready.get_output())
    );
    assert!(
        stderr_of(confirm.get_output()).contains("it has started"),
        "{}",
        stderr_of(confirm.get_output())
    );
    assert!(shown.contains("o1 status=running\n"), "{shown}");
}
