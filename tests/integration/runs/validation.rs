//! Provides trials of validation reviews, to support legacy halt clearance
//! so that unrelated halts and new faults remain in force during review.

use crate::support::database::{record_new_fakes_in, server};
use crate::support::{Fake, assert_has, job::CONFIG, streams::claude_stream, wait_until};

const CLEAR: &[&str] = &[
    "halt",
    "clear",
    "validation-changed",
    "--reason",
    "Restored reviewed checks",
    "--evidence",
    "`check list` now matches the approved checks",
];

fn setup(code: &str) -> Fake {
    let fake = Fake::without_vendor();
    fake.install("claude");
    fake.write_config("default", CONFIG);
    fake.refused(&["halt", "raise", code, "First packet changed"], 3);
    fake.set(
        "stdout",
        &claude_stream(r#"{"approve":true,"reason":"Original checks restored"}"#),
    );
    fake
}

#[test]
fn only_a_fresh_approval_clears_the_reviewed_validation_halts() {
    let fake = setup(CLEAR[2]);
    fake.rejects(
        &CLEAR[..3],
        "super-code halt clear --reason WHY --evidence PROOF",
    );
    fake.refused(
        &[
            "halt",
            "raise",
            "validation-changed",
            "Second packet changed",
        ],
        3,
    );
    fake.set(
        "stdout-1",
        &claude_stream(r#"{"approve":false,"reason":"Need proof"}"#),
    );
    fake.refused(&CLEAR[..5], 2);
    let mut empty = CLEAR.to_vec();
    empty[6] = "";
    fake.super_code(&empty).assert().failure();
    assert_eq!(fake.calls(), 0);
    fake.rejects(CLEAR, "Need proof");
    assert_eq!(fake.calls(), 1);
    assert_eq!(fake.stdout_of(&["halt", "show"]).lines().count(), 2);
    let approved = fake.stdout_of(CLEAR);
    assert_eq!(fake.calls(), 2);
    assert_has(
        &approved,
        &[
            "cleared=validation-changed",
            "halts=1,2",
            "review_run=2",
            "Original checks restored",
        ],
    );
    assert!(fake.stdout_of(&["halt", "show"]).is_empty());
    let audit = fake.stdout_of(&["halt", "show", "--all"]);
    assert_eq!(audit.lines().count(), 2);
    assert!(audit.lines().all(|line| line.contains("review run 2")));
    let review = fake.record("2");
    assert_has(
        review["prompt"].as_str().unwrap(),
        &[
            "First packet changed",
            "Second packet changed",
            CLEAR[4],
            CLEAR[6],
        ],
    );
}

#[test]
fn a_validation_review_never_grants_permission_to_other_work_or_new_halts() {
    let fake = setup(CLEAR[2]);
    fake.set(
        "act",
        r#"
[ "$FAKE_CALL" = "$FAKE_STATE/call-1" ] || exit 1
super-code run --purpose ask-claude other > "$FAKE_STATE/nested" 2>&1
super-code halt clear --reason nested --evidence proof > "$FAKE_STATE/clear" 2>&1
touch "$FAKE_STATE/ready"
while [ ! -f "$FAKE_STATE/answered" ]; do sleep 0.1; done
"#,
    );
    std::thread::scope(|scope| {
        let mut clear = fake.super_code(CLEAR);
        let reply = scope.spawn(move || clear.output().unwrap());
        wait_until("reviewer ready", || {
            fake.path("state/ready").is_file() || reply.is_finished()
        });
        let raised = fake
            .super_code(&["halt", "raise", CLEAR[2], "Another fault"])
            .output();
        fake.set("answered", "");
        assert_eq!(raised.unwrap().status.code(), Some(3));
        assert!(!reply.join().unwrap().status.success());
    });
    assert_has(&fake.read_state("nested"), &["validation reviewer"]);
    assert_has(&fake.read_state("clear"), &["validation reviewer"]);
    assert_eq!(fake.calls(), 1);
    let open = fake.stdout_of(&["halt", "show"]);
    assert_has(&open, &["First packet changed", "Another fault"]);
    fake.refused(
        &["halt", "raise", "config-broken", "Check configuration"],
        3,
    );
    let mut unrelated = CLEAR.to_vec();
    unrelated[2] = "config-broken";
    fake.super_code(&unrelated).assert().failure();
    fake.super_code(CLEAR).assert().failure();
    assert_eq!(fake.calls(), 1);
    assert_eq!(fake.stdout_of(&["halt", "show"]).lines().count(), 3);
}

#[test]
fn legacy_packet_and_command_faults_also_keep_their_review_reference() {
    let postgres = server().map(|server| server.new_database("validation_review"));
    for database in std::iter::once(None).chain(postgres.as_deref().map(Some)) {
        for code in ["packet-missing", "check-cannot-run", "prompt-fit-failed"] {
            record_new_fakes_in(database);
            let fake = setup(code);
            record_new_fakes_in(None);
            let mut request = CLEAR.to_vec();
            request[2] = code;
            fake.stdout_of(&request);
            assert_eq!(fake.calls(), 1);
            assert!(fake.stdout_of(&["halt", "show"]).is_empty());
            assert!(
                fake.stdout_of(&["halt", "show", "--all"])
                    .contains("review run ")
            );
        }
    }
}

#[test]
fn mixed_validation_faults_need_one_review_of_every_open_record() {
    let fake = setup("validation-changed");
    fake.refused(
        &["halt", "raise", "packet-missing", "Restored original file"],
        3,
    );
    fake.rejects(
        &CLEAR[..2],
        "super-code halt clear --reason WHY --evidence PROOF",
    );
    fake.super_code(CLEAR).assert().failure();
    assert_eq!(fake.calls(), 0);
    let all = [&CLEAR[..2], &CLEAR[3..]].concat();
    assert_has(
        &fake.stdout_of(&all),
        &["cleared=packet-missing,validation-changed", "halts=1,2"],
    );
    assert_eq!(fake.calls(), 1);
    let review = fake.record("1");
    assert_has(
        review["prompt"].as_str().unwrap(),
        &["First packet changed", "Restored original file"],
    );
    assert!(fake.stdout_of(&["halt", "show"]).is_empty());

    let fake = setup("packet-missing");
    fake.refused(&["halt", "raise", "store-unreachable", "Check store"], 3);
    fake.rejects(&all, "requires terminal confirmation");
    assert_eq!(fake.calls(), 0);
    assert_eq!(fake.stdout_of(&["halt", "show"]).lines().count(), 2);
}

#[test]
fn a_failed_write_keeps_the_whole_reviewed_group_open() {
    let name = "review_group";
    for pg in std::iter::once(None).chain(server().map(Some)) {
        let url = pg.map(|server| server.new_database(name));
        record_new_fakes_in(url.as_deref());
        let fake = setup(CLEAR[2]);
        record_new_fakes_in(None);
        fake.refused(&["halt", "raise", CLEAR[2], "Second packet changed"], 3);
        if let Some(server) = pg {
            server.client(name).batch_execute(
                "CREATE FUNCTION interrupt() RETURNS trigger LANGUAGE plpgsql AS
                 $$ BEGIN RAISE EXCEPTION 'review interrupted'; END $$;
                 CREATE TRIGGER refuse BEFORE UPDATE OF cleared_at ON halt
                 FOR EACH ROW WHEN (OLD.message = 'Second packet changed') EXECUTE FUNCTION interrupt()",
            ).unwrap();
        } else {
            rusqlite::Connection::open(fake.path("store/runs.db"))
                .unwrap()
                .execute_batch(
                    "CREATE TRIGGER refuse BEFORE UPDATE OF cleared_at ON halt
                     WHEN OLD.message = 'Second packet changed'
                     BEGIN SELECT RAISE(ABORT, 'review interrupted'); END;",
                )
                .unwrap();
        }
        fake.rejects(CLEAR, "review interrupted");
        assert_eq!(fake.calls(), 1);
        let open = fake.stdout_of(&["halt", "show"]);
        assert_has(&open, &["First packet changed", "Second packet changed"]);
        assert!(
            !fake
                .stdout_of(&["halt", "show", "--all"])
                .contains("review run")
        );
    }
}
