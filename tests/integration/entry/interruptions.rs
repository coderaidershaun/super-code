//! Provides failures of optional and delegated checks, to support recovery
//! so that a provider or store outage cannot spend another model turn.

use super::{CONFIG, IMPROVED, VAGUE, assert_has, claude_stream, fitting, stderr_of};
use crate::support::database::server;

const RUN: &[&str] = &[
    "run",
    "--purpose",
    "ask-claude",
    "--fit-prompt",
    "improve",
    "go",
];
const QUOTA: &str =
    r#"{"type":"result","session_id":"check","is_error":true,"result":"Usage limit reached"}"#;

#[test]
fn quota_during_a_check_or_rewrite_stops_before_the_worker() {
    for (turn, delegated) in [(1, false), (2, false), (1, true)] {
        let fake = fitting(&["no_done"], IMPROVED);
        fake.set(&format!("stdout-{turn}"), QUOTA);
        let mut command = fake.super_code(RUN);
        if delegated {
            command
                .env("SUPER_CODE_RUN", "42")
                .env("SUPER_CODE_JOB", "9");
        }
        let attempt = command.assert().code(1);
        let error = stderr_of(attempt.get_output());
        assert_has(
            &error,
            &[
                "paused (capacity)",
                "No worker was launched",
                "Retry the original command",
                &format!("super-code show {turn}"),
            ],
        );
        assert!(attempt.get_output().stdout.is_empty());
        assert_eq!(fake.calls(), turn);
        assert_eq!(fake.record(&turn.to_string())["interruption"], "capacity");
        assert!(fake.stdout_of(&["halt", "show"]).is_empty());
        fake.set(
            &format!("stdout-{}", turn + 1),
            &claude_stream(r#"{"improve":false,"reasons":[]}"#),
        );
        fake.stdout_of(RUN);
        assert_eq!(fake.calls(), turn + 2);
    }
}

#[test]
fn an_interactive_request_still_reaches_its_existing_lead_with_recovery_guidance() {
    let fake = fitting(&[], "");
    fake.set("stdout-1", QUOTA);
    let start = fake
        .super_code(&["start", "--vendor", "claude", VAGUE])
        .assert()
        .success();
    let output = start.get_output();
    assert!(String::from_utf8_lossy(&output.stdout).ends_with(&format!("\n{VAGUE}\n")));
    assert_has(
        &stderr_of(output),
        &["the prompt check failed", "super-code resume 1"],
    );
    assert_eq!(fake.read_job("prompt.md").trim_end(), VAGUE);
    assert!(!fake.job_file("improved.md").exists());
    assert_eq!(fake.calls(), 1);
    assert_eq!(fake.record("1")["interruption"], "capacity");
}

#[test]
fn a_delegated_check_reports_the_original_halt() {
    let fake = fitting(&[], "");
    let profile = CONFIG.replacen("effort: low", "effort: low, skills: [code-magic]", 1);
    fake.write_config("default", &profile);
    let mut command = fake.super_code(RUN);
    command
        .env("SUPER_CODE_RUN", "42")
        .env("SUPER_CODE_JOB", "9");
    let attempt = command.assert().code(3);
    assert_has(
        &stderr_of(attempt.get_output()),
        &["super-code HALT: skill-missing", "code-magic"],
    );
    assert_eq!(fake.calls(), 0);
}

#[test]
fn sqlite_write_errors_cannot_turn_a_check_into_an_unchecked_launch() {
    let fake = fitting(&[], "");
    fake.stdout_of(&["halt", "show"]);
    let db = rusqlite::Connection::open(fake.path("store/runs.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_check BEFORE INSERT ON raw_line WHEN NEW.run_id = 1
         BEGIN SELECT RAISE(ABORT, 'refused the first write'); END;",
    )
    .unwrap();
    let error = fake.refused(RUN, 1);
    assert_has(&error, &["run store failed", "refused the first write"]);
    assert_eq!(fake.calls(), 1);
    assert_eq!(fake.query::<i64>("SELECT id FROM run"), [1]);
}

#[test]
fn postgres_check_write_failures_reach_the_caller_with_the_original_status() {
    let Some(server) = server() else { return };
    let url = server.new_database("prompt_loss");
    let mut db = server.client("prompt_loss");
    for (project, delegated, code) in [
        ("optional", false, 3),
        ("delegated", true, 3),
        ("ordinary", false, 1),
    ] {
        let fake = fitting(&[], "");
        fake.write(
            ".super-code/database.yaml",
            format!("project: {project}\nurl: {url}\n"),
        );
        fake.stdout_of(&["halt", "show"]);
        if project == "optional" {
            db.batch_execute(
                "CREATE FUNCTION fail_check() RETURNS trigger LANGUAGE plpgsql AS
                 $$ BEGIN
                    IF NEW.project = 'ordinary' THEN RAISE EXCEPTION 'write failed'; END IF;
                    RAISE query_canceled;
                 END $$;
                 CREATE TRIGGER fail_check BEFORE INSERT ON raw_line
                 FOR EACH ROW WHEN (NEW.run_id = 1) EXECUTE FUNCTION fail_check()",
            )
            .unwrap();
        }
        let mut command = fake.super_code(RUN);
        if delegated {
            command
                .env("SUPER_CODE_RUN", "42")
                .env("SUPER_CODE_JOB", "9");
        }
        let attempt = command.assert().code(code);
        let out = attempt.get_output();
        assert!(out.stdout.is_empty());
        assert_eq!(fake.calls(), 1);
        assert!(!stderr_of(out).contains("goes through unchanged"));
        if code == 3 {
            assert!(stderr_of(out).starts_with("super-code HALT: store-unreachable:"));
            assert_eq!(fake.record("1")["interruption"], "store_lost");
        } else {
            assert_has(&stderr_of(out), &["the database at", "write failed"]);
        }
    }
}
