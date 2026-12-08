//! Tests `super-code check`: super-code runs the command checks itself, only the
//! orchestrator records a judgement, a job is done only when every must passes,
//! and a validation file changed after confirmation halts all work.

use std::fs;

use crate::packets::{VALIDATION, confirmed};
use crate::support::{Fake, stderr_of};

fn check(fake: &Fake, args: &[&str]) -> assert_cmd::Command {
    let mut command = fake.super_code(&[&["check"], args].concat());
    command.env(
        "SUPER_CODE_PACKET",
        fake.project_file(".super-code/jobs/1/o1"),
    );
    command
}

/// What a check command printed, without its last line, the meter.
fn stdout(fake: &Fake, args: &[&str]) -> String {
    let assert = check(fake, args).assert().success();
    let printed = String::from_utf8_lossy(&assert.get_output().stdout).into_owned();
    match printed.rsplit_once("meter: ") {
        Some((before, _)) => before.to_owned(),
        None => printed,
    }
}

fn refusal(fake: &Fake, args: &[&str]) -> String {
    let assert = check(fake, args).assert().code(1);
    stderr_of(assert.get_output())
}

#[test]
fn a_command_check_is_run_by_super_code_and_its_failure_is_shown() {
    let fake = confirmed(VALIDATION);

    let failed = stdout(&fake, &["run"]);
    fs::write(fake.project_file("out.txt"), "hello\n").expect("work");
    let passed = stdout(&fake, &["run", "M1"]);

    assert!(failed.starts_with("M1 fail: exit 2 (expected 0)\n"));
    assert_eq!(passed, "M1 pass\n");
    let listed = stdout(&fake, &["list"]);
    assert!(listed.starts_with("id=M1 level=must kind=run result=pass "));
    assert!(listed.contains("id=N1 level=negotiable kind=observe result=- "));
}

#[test]
fn no_agent_can_record_a_command_check_or_a_judgement_without_a_place() {
    let fake = confirmed(VALIDATION);

    let command = refusal(&fake, &["pass", "M1", "--evidence", "`out.txt` has it"]);
    let no_anchor = refusal(
        &fake,
        &["pass", "N1", "--evidence", "I read it and it is fine"],
    );
    let no_file = refusal(
        &fake,
        &["pass", "N1", "--evidence", "notes.md:1 names out.txt"],
    );
    fs::write(fake.project_file("notes.md"), "out.txt\n").expect("notes");
    let recorded = stdout(
        &fake,
        &["pass", "N1", "--evidence", "notes.md:1 names out.txt"],
    );

    assert!(command.contains("super-code runs this check: super-code check run M1"));
    assert!(no_anchor.contains("the evidence names no place"));
    assert!(no_file.contains("no path the evidence names exists"));
    assert_eq!(recorded, "N1 pass recorded\n");
}

#[test]
fn a_worker_cannot_judge() {
    let fake = confirmed(VALIDATION);

    let assert = check(&fake, &["fail", "N1", "--reason", "no notes"])
        .env("SUPER_CODE_RUN", "5")
        .assert()
        .code(1);

    assert!(stderr_of(assert.get_output()).contains("only the orchestrator of this packet"));
}

#[test]
fn the_levels_decide_fail_and_block() {
    let fake = confirmed(VALIDATION);

    let fail_must = refusal(&fake, &["fail", "M1", "--reason", "hard"]);
    let block_negotiable = refusal(&fake, &["block", "N1", "--reason", "hard"]);

    assert!(fail_must.contains("M1 is a must: fix it, or block it"));
    assert!(block_negotiable.contains("N1 is a negotiable"));
}

#[test]
fn done_is_refused_while_a_must_is_open_and_accepted_after() {
    let fake = confirmed(VALIDATION);

    let open = refusal(&fake, &["done"]);
    fs::write(fake.project_file("out.txt"), "hello\n").expect("work");
    let unrecorded = refusal(&fake, &["done"]);
    stdout(
        &fake,
        &["fail", "N1", "--reason", "the brief names no notes file"],
    );
    let accepted = stdout(&fake, &["done"]);

    assert_eq!(
        open,
        "error: Not done. Open musts: M1 (fail: exit 2 (expected 0)). N1 has no record. Fix \
         them, or block a must that cannot be met. Then run super-code check done again.\n"
    );
    assert!(unrecorded.contains("N1 has no record"));
    assert!(accepted.ends_with(
        "Done. All musts pass. Negotiables not met: N1.\nEnd your turn now with your report.\n"
    ));
    let shown = fake.stdout_of(&["packets", "show", "1"]);
    assert!(shown.contains("o1 status=done_with_shortfalls\n"));
    let after = refusal(&fake, &["run"]);
    assert!(after.contains("packet o1 is done_with_shortfalls; it records nothing more"));
}

#[test]
fn a_blocked_must_ends_the_packet() {
    let fake = confirmed(VALIDATION);

    let blocked = stdout(&fake, &["block", "M1", "--reason", "grep is not installed"]);

    assert_eq!(
        blocked,
        "M1 is blocked. The request stops. Stop now, and end with the reason.\n"
    );
    assert!(refusal(&fake, &["pass", "N1", "--evidence", "x.md"]).contains("is blocked"));
}

#[test]
fn a_validation_changed_after_confirmation_halts_all_work() {
    let fake = confirmed(VALIDATION);
    let path = fake.project_file(".super-code/jobs/1/o1/validation.yaml");
    fs::write(&path, VALIDATION.replace("hello", "hullo")).expect("edit");

    let assert = check(&fake, &["list"]).assert().code(3);

    assert!(stderr_of(assert.get_output()).starts_with("super-code HALT: validation-changed: "));
}

#[test]
fn check_needs_a_packet() {
    let fake = confirmed(VALIDATION);

    let assert = fake.super_code(&["check", "list"]).assert().code(1);

    assert!(stderr_of(assert.get_output()).contains("no packet"));
}
