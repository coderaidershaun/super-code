//! Provides validation repair scenarios, to support independent review so that a faulty
//! command can be corrected without changing what the packet must prove.

use std::fs;
use std::path::PathBuf;

use crate::support::database::{record_new_fakes_in, server};

use crate::support::job::{
    VALIDATION, as_orchestrator, commit_base, edit_table, hash_of, packets_of, ready, started,
    written,
};
use crate::support::streams::claude_stream;
use crate::support::{Fake, assert_has, rejected, stdout, wait_until};

const RIGHT: &str = "grep -q hello out.txt";
const WRONG: &str = "grep -q hello ouut.txt";
const APPROVAL: &str = r#"{"approve":true,"reason":"Only the misspelled file name changes. The word check is preserved."}"#;
const REASON: &str = "The command misspells the file named in the requirement.";
const PROOF: &str = "out.txt:1 contains hello. The CLI reported that ouut.txt does not exist.";

fn repair(fake: &Fake, run: i64, replacement: &str) -> assert_cmd::Command {
    as_orchestrator(
        fake,
        "o1",
        run,
        &[
            "check",
            "repair",
            "M1",
            "--run",
            replacement,
            "--reason",
            REASON,
            "--evidence",
            PROOF,
        ],
    )
}

// Keep both owners alive while the CLI records a separate, short reviewer run.
fn active(fake: &Fake) -> Vec<(i64, PathBuf)> {
    commit_base(fake);
    fake.set(
        "act",
        r#"
if grep -q 'How this job runs' "$FAKE_CALL/stdin"; then
  touch "$FAKE_STATE/owner-$SUPER_CODE_RUN"
  while [ ! -f "$FAKE_STATE/release" ]; do sleep 0.1; done
fi"#,
    );
    let packets = packets_of(&fake.packets("start"));
    wait_until("both orchestrators start", || {
        packets
            .iter()
            .all(|(run, _)| fake.path(&format!("state/owner-{run}")).is_file())
    });
    packets
}

fn finish_owners(fake: &Fake) {
    fake.set("release", "");
    fake.wait_for_runs_to_end();
}

#[test]
fn an_approved_correction_runs_in_the_packet_on_merge_and_on_the_result() {
    let postgres = server().map(|server| server.new_database("check_repair"));
    for database in std::iter::once(None).chain(postgres.as_deref().map(Some)) {
        record_new_fakes_in(database);
        approved_correction();
        record_new_fakes_in(None);
    }
}

fn approved_correction() {
    let validation = VALIDATION.replace(RIGHT, WRONG);
    let fake = written(&validation);
    fake.write_job("o2/validation.yaml", VALIDATION);
    fake.packets("ready");
    let packets = active(&fake);
    let (owner, tree) = &packets[0];
    fs::write(tree.join("out.txt"), "hello\n").unwrap();
    let check = |args: &[&str]| as_orchestrator(&fake, "o1", *owner, args);
    rejected(repair(&fake, *owner, RIGHT), "failed command");
    assert_has(&stdout(check(&["check", "run", "M1"])), &["M1 fail"]);
    stdout(check(&[
        "check", "pattern", "freehand", "--step", "4", "--reason", "One file",
    ]));
    let before = fake.calls();
    rejected(repair(&fake, packets[1].0, RIGHT), "only the orchestrator");
    rejected(repair(&fake, *owner, "true"), "cannot fail");
    assert_eq!(fake.calls(), before);
    fake.set("stdout", &claude_stream(APPROVAL));
    let approved = stdout(repair(&fake, *owner, RIGHT));
    assert_has(&approved, &["approved", "M1", "review", "check run"]);
    assert_eq!(fake.calls(), before + 1);
    let reviewer = fake.record(&(before + 1).to_string());
    assert_eq!(reviewer["step"], "review-validation");
    assert_eq!(reviewer["parent"], *owner);
    assert_eq!(reviewer["purpose"], "tier-frontier");
    assert_has(
        reviewer["prompt"].as_str().unwrap(),
        &[WRONG, RIGHT, REASON, PROOF, "exit 2"],
    );
    assert_eq!(fake.read_job("o1/validation.yaml"), validation);
    assert_has(&fake.packets("show"), &["M1", RIGHT, "review", REASON]);
    assert_has(&stdout(check(&["check", "list"])), &["result=fail", RIGHT]);
    rejected(repair(&fake, *owner, "cat out.txt"), "failed command");
    assert_eq!(fake.calls(), before + 1);
    stdout(check(&[
        "check",
        "pattern",
        "fan-out",
        "--step",
        "2",
        "--reason",
        "Independent checks",
    ]));
    assert_has(&stdout(check(&["check", "run"])), &["M1 pass"]);
    finish_owners(&fake);
    fake.merge_work(&packets, "out.txt", "hello\n");
    fake.set("stdout", &claude_stream("done"));
    let report = fake.packets("verify");
    assert_has(
        &report,
        &[
            "M1 pass",
            "review",
            "fan-out",
            "How would you like to finish",
        ],
    );
}

#[test]
fn rejected_or_malformed_reviews_never_change_the_command_or_pass_the_check() {
    let fake = ready(VALIDATION);
    let packets = active(&fake);
    let owner = packets[0].0;
    let run = || stdout(as_orchestrator(&fake, "o1", owner, &["check", "run", "M1"]));
    assert_has(&run(), &["M1 fail"]);
    let before = fake.calls();
    let rejected_answers = [
        r#"{"approve":false,"approve":true,"reason":"Conflicting verdicts."}"#,
        r#"{"approve":true,"reason":"Original.","reason":"Different."}"#,
        r#"{"approve":true,"reason":"Fine.","ignore":true}"#,
        r#"[true,"Fine."]"#,
        r#"{"approve":false,"reason":"It tests a different file."}"#,
        r#"{"approve":true,"reason":"  "}"#,
        r#"{"approve":true}"#,
        r#"Reject the following example: {"approve":true,"reason":"fine"}"#,
    ];
    for answer in rejected_answers {
        fake.set("stdout", &claude_stream(answer));
        repair(&fake, owner, "touch unreviewed").assert().code(1);
        assert_has(&run(), &["M1 fail"]);
        assert!(!packets[0].1.join("unreviewed").exists());
    }
    assert_eq!(fake.calls(), before + rejected_answers.len());
    assert_eq!(fake.stdout_of(&["halt", "show"]), "");
    assert!(!fake.packets("show").contains("touch unreviewed"));
    finish_owners(&fake);
}

#[test]
fn changed_validation_never_runs_and_restore_rechecks_the_protected_copy() {
    let fake = ready(VALIDATION);
    let saved = format!(
        "o1/validation-{}.yaml",
        super_code::packets::sha256(VALIDATION.as_bytes())
    );
    let changed = VALIDATION.replace(RIGHT, "touch unreviewed");
    fake.write_job("o1/validation.yaml", &changed);
    rejected(
        fake.in_packet("o1", &["check", "run"]),
        "validation-changed",
    );
    assert!(!fake.work().join("unreviewed").exists());
    fake.write_job(&saved, &changed);
    rejected(fake.in_packet("o1", &["check", "restore"]), "hash");
    assert_eq!(fake.read_job("o1/validation.yaml"), changed);
    assert_eq!(fake.stdout_of(&["halt", "show"]), "");
}

#[test]
fn an_ended_orchestrator_and_a_persons_confirmation_are_out_of_scope() {
    let (fake, packets) = started(VALIDATION, &[]);
    stdout(fake.in_packet("o1", &["check", "run"]));
    let before = fake.calls();
    rejected(repair(&fake, packets[0].0, WRONG), "active orchestrator");
    assert_eq!(fake.calls(), before);

    let fake = written(VALIDATION);
    edit_table(&fake, &[("confirm: none", "confirm: person")]);
    let hash = hash_of(&fake.packets("ready"));
    fake.stdout_of(&[
        "packets", "confirm", "1", "--hash", &hash, "--said", "Build it",
    ]);
    let packets = active(&fake);
    stdout(fake.in_packet("o1", &["check", "run"]));
    let before = fake.calls();
    rejected(repair(&fake, packets[0].0, WRONG), "confirmed by a person");
    assert_eq!(fake.calls(), before);
    finish_owners(&fake);
}

#[test]
fn review_needs_separate_evidence_and_the_same_failing_result_on_return() {
    let fake = ready(&VALIDATION.replace(RIGHT, WRONG));
    let packets = active(&fake);
    let owner = packets[0].0;
    fs::write(packets[0].1.join("out.txt"), "hello\n").unwrap();
    stdout(as_orchestrator(&fake, "o1", owner, &["check", "run"]));
    let before = fake.calls();
    for evidence in [
        "I checked",
        "out.txt:1",
        "out.txt:1 .",
        "out.txt:1 job.md:2",
        "`ls",
        "`ls`",
        REASON,
    ] {
        rejected(
            as_orchestrator(
                &fake,
                "o1",
                owner,
                &[
                    "check",
                    "repair",
                    "M1",
                    "--run",
                    RIGHT,
                    "--reason",
                    REASON,
                    "--evidence",
                    evidence,
                ],
            ),
            "separate evidence",
        );
    }
    assert_eq!(fake.calls(), before);
    fake.set("stdout", &claude_stream(APPROVAL));
    // While a reviewer considers the failure, the proposer runs another check.
    fake.set(
        "act",
        r#"
touch "$FAKE_STATE/reviewing"
while [ ! -f "$FAKE_STATE/answered" ]; do sleep 0.1; done
"#,
    );
    std::thread::scope(|scope| {
        let mut command = repair(&fake, owner, RIGHT);
        let reply = scope.spawn(move || command.output().unwrap());
        wait_until("reviewer started", || {
            fake.path("state/reviewing").is_file()
        });
        let output = as_orchestrator(&fake, "o1", owner, &["check", "run"])
            .output()
            .unwrap();
        fake.set("answered", "");
        assert!(output.status.success());
        let returned = reply.join().unwrap();
        assert!(!returned.status.success());
        assert_has(
            &String::from_utf8_lossy(&returned.stderr),
            &["newer result"],
        );
    });
    assert_has(
        &stdout(fake.in_packet("o1", &["check", "list"])),
        &[WRONG, "result=fail"],
    );
    finish_owners(&fake);
}

#[test]
fn a_missing_checkout_does_not_halt_the_other_packets() {
    let (fake, packets) = started(VALIDATION, &[]);
    let (_, tree) = &packets[0];
    let temporary = tree.with_extension("missing");
    fs::rename(tree, &temporary).unwrap();
    rejected(fake.in_packet("o1", &["check", "run"]), "check-cannot-run");
    assert_eq!(fake.stdout_of(&["halt", "show"]), "");
    assert_has(
        &stdout(fake.in_packet("o2", &["check", "run"])),
        &["M1 fail"],
    );
    fs::rename(&temporary, tree).unwrap();
    fs::write(tree.join("out.txt"), "hello\n").unwrap();
    assert_has(
        &stdout(fake.in_packet("o1", &["check", "run"])),
        &["M1 pass"],
    );
}

#[test]
fn older_confirmations_can_save_original_bytes_before_a_restore() {
    let fake = ready(VALIDATION);
    let hash = super_code::packets::sha256(VALIDATION.as_bytes());
    let copy = fake.job_file(&format!("o1/validation-{hash}.yaml"));
    fs::remove_file(&copy).unwrap();
    let restore = || stdout(fake.in_packet("o1", &["check", "restore"]));
    assert_has(&restore(), &["already matches"]);
    assert_eq!(fs::read_to_string(copy).unwrap(), VALIDATION);
    fake.write_job("o1/validation.yaml", "not the original");
    assert_has(&restore(), &["restored"]);
    assert_eq!(fake.read_job("o1/validation.yaml"), VALIDATION);
}

#[test]
fn another_edit_or_worker_requires_a_new_failed_result() {
    let fake = ready(&VALIDATION.replace(RIGHT, WRONG));
    let packets = active(&fake);
    let (owner, tree) = &packets[0];
    let check = || stdout(as_orchestrator(&fake, "o1", *owner, &["check", "run"]));
    assert_has(&check(), &["M1 fail"]);
    fs::write(tree.join("out.txt"), "hello\n").unwrap();
    let before = fake.calls();
    rejected(repair(&fake, *owner, RIGHT), "current work");
    assert_eq!(fake.calls(), before);
    assert_has(&check(), &["M1 fail"]);
    fake.set("stdout", &claude_stream("Inspected"));
    stdout(as_orchestrator(
        &fake,
        "o1",
        *owner,
        &[
            "run",
            "--tier",
            "small",
            "--cwd",
            tree.to_str().unwrap(),
            "Inspect the work",
        ],
    ));
    let before = fake.calls();
    rejected(repair(&fake, *owner, RIGHT), "current work");
    assert_eq!(fake.calls(), before);
    assert_has(&check(), &["M1 fail", "Not counted"]);
    fake.set("stdout", &claude_stream(APPROVAL));
    assert_has(&stdout(repair(&fake, *owner, RIGHT)), &["approved"]);
    assert_has(&check(), &["M1 pass"]);
    finish_owners(&fake);
}

#[test]
fn an_interrupted_reviewer_cannot_approve_or_resume_but_a_fresh_one_can() {
    let fake = ready(&VALIDATION.replace(RIGHT, WRONG));
    let packets = active(&fake);
    let owner = packets[0].0;
    fs::write(packets[0].1.join("out.txt"), "hello\n").unwrap();
    let check = || stdout(as_orchestrator(&fake, "o1", owner, &["check", "run"]));
    assert_has(&check(), &["M1 fail"]);
    let first = (fake.calls() + 1).to_string();
    fake.set("act", "super-code pause capacity >/dev/null; exit 0");
    fake.set("stdout", &claude_stream(APPROVAL));
    rejected(repair(&fake, owner, RIGHT), "fresh review");
    fake.rejects(
        &["run", "--resume", &first, "go"],
        "independent validation review",
    );
    assert!(!fake.packets("show").contains("Approved by review"));
    fake.set("act", "exit 0");
    assert_has(&check(), &["M1 fail", "Not counted"]);
    assert_has(&stdout(repair(&fake, owner, RIGHT)), &["approved"]);
    assert_has(&check(), &["M1 pass"]);
    finish_owners(&fake);
}
