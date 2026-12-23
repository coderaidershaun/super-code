//! Provides interrupted planning trials, to support a person's corrections
//! so that a lost launch cannot silently restore an earlier approval screen.

use crate::master::{project, report};
use crate::support::{Fake, database, job, streams::claude_stream, wait_until};
use serde_json::json;

const RETRY: &[&str] = &["master", "launch", "1", "--retry", "1", "--fresh"];
const RESUME: &[&str] = &["master", "resume", "1"];
const READY: &[&str] = &["packets", "ready", "1"];
const CHANGE: &str = "Specify the greeting exactly.\nKeep the existing exit code.";

fn assignment() -> Fake {
    let fake = project();
    fake.stdout_of(&["master", "start", "Build the app"]);
    fake.stdout_of(&["master", "add", "1", "Greeting", "Build hello-world"]);
    job::edit_table(&fake, &[("confirm: none", "confirm: person")]);
    fake.write_job("brief.md", "Build hello-world.");
    fake.write_job("orchestrators.txt", "label=Greeting\n");
    fake.packets("new");
    fake.write_packet("o1", job::VALIDATION);
    fake.set("stdout", &claude_stream("Please review the plan."));
    fake
}

fn confirm(hash: &str) -> [&str; 7] {
    [
        "packets", "confirm", "1", "--hash", hash, "--said", "Build it",
    ]
}

fn revise(text: &str) -> [&str; 7] {
    [
        "master",
        "launch",
        "1",
        "--retry",
        "1",
        "--instruction",
        text,
    ]
}

#[test]
fn requests_survive_failed_registration_a_hold_and_a_turn_without_a_review() {
    let fake = assignment();
    let old = job::hash_of(&fake.stdout_of(READY));
    std::fs::remove_file(fake.path("bin/claude")).unwrap();
    let second = "Retain the old flag.";
    for instruction in [CHANGE, CHANGE, second] {
        fake.rejects(&revise(instruction), "claude");
    }
    let saved = &report(&fake, RESUME)["jobs"][0];
    assert!(saved["lead"].is_null());
    assert_eq!(saved["stage"], "revise");
    assert_eq!(saved["pending_revisions"], json!([CHANGE, second]));
    assert_eq!(saved["assignment"], "Build hello-world");
    assert_eq!(saved["next"], "super-code master launch 1 --retry 1");
    assert_eq!(saved["supervise"], saved["next"]);
    assert!(
        fake.stdout_of(&["watch", "--once"])
            .contains("status=revise")
    );
    assert!(!fake.stdout_of(&["master", "status", "1"]).contains(second));
    fake.rejects(&confirm(&old), "revision is pending");
    fake.rejects(READY, "revision is pending");
    fake.stdout_of(&["master", "stop", "1"]);
    fake.stdout_of(&["master", "resume", "1", "--release-stop"]);
    fake.install("claude");
    fake.stdout_of(RETRY);
    fake.wait_for_runs_to_end();
    let prompt = fake.call(1).1;
    assert_eq!(prompt.matches(CHANGE).count(), 1);
    assert!(prompt.find(CHANGE).unwrap() < prompt.find(second).unwrap());
    assert_eq!(report(&fake, RESUME)["jobs"][0]["stage"], "revise");
    fake.rejects(&confirm(&old), "revision is pending");
}

#[test]
fn a_fresh_lead_reopens_an_interrupted_revision_only_until_the_new_screen() {
    for url in [
        None,
        database::server().map(|s| s.new_database("master_revisions")),
    ] {
        database::record_new_fakes_in(url.as_deref());
        let fake = assignment();
        database::record_new_fakes_in(None);
        fake.set(
            "act",
            r#"case "$SUPER_CODE_RUN" in
          1) super-code packets ready 1 > "$FAKE_STATE/original" ;;
          3) echo 'Use exactly hello-world.' >> .super-code/jobs/1/o1/job.md
             super-code packets ready 1 > "$FAKE_STATE/revised" && touch "$FAKE_STATE/rendered" ;;
        esac"#,
        );
        fake.set("stdout-2",
            r#"{"type":"result","is_error":true,"session_id":"revision","result":"Usage limit reached"}"#);
        fake.stdout_of(&["master", "launch", "1"]);
        fake.wait_for_runs_to_end();
        let old = job::hash_of(&fake.read_state("original"));
        fake.stdout_of(&revise(CHANGE));
        fake.wait_for_runs_to_end();
        let paused = &report(&fake, RESUME)["jobs"][0];
        assert_eq!(paused["stage"], "paused");
        assert_eq!(paused["pending_revisions"], json!([CHANGE]));
        fake.rejects(&confirm(&old), "revision is pending");
        fake.set("hold", "");
        fake.stdout_of(RETRY);
        wait_until("revised screen", || fake.path("state/rendered").is_file());
        let revised = job::hash_of(&fake.read_state("revised"));
        assert_ne!(old, revised);
        assert!(fake.call(3).1.contains(CHANGE));
        fake.rejects(&confirm(&revised), "still working");
        fake.release();
        fake.wait_for_runs_to_end();
        let review = &report(&fake, RESUME)["jobs"][0];
        assert_eq!(review["stage"], "review");
        assert!(review.get("pending_revisions").is_none());
        fake.rejects(&confirm(&old), "changed since that screen");
        fake.stdout_of(RETRY);
        fake.wait_for_runs_to_end();
        assert!(!fake.call(4).1.contains(CHANGE));
        fake.stdout_of(&confirm(&revised));
        assert_eq!(report(&fake, RESUME)["jobs"][0]["stage"], "confirmed");
    }
}
