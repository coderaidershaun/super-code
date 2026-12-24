//! Provides mixed packet recovery trials, to support interrupted builds so that a
//! stopped sibling cannot hide a resumable owner or grant it extra attempts.

use super::{QUOTA, VALIDATION, WAIT, assert_has, events, packet, report};
use crate::support::{database, job, stdout};

#[test]
fn a_master_assignment_waiting_for_stdin_cannot_outlive_a_stop_and_release() {
    use std::io::Write;
    use std::process::Stdio;
    use super_code::store::{Assignment, Store, place};

    for url in [
        None,
        database::server().map(|s| s.new_database("stale_add")),
    ] {
        database::record_new_fakes_in(url.as_deref());
        let fake = crate::master::project();
        database::record_new_fakes_in(None);
        fake.stdout_of(&["master", "start", "Prepare release"]);
        let folder = fake.project_file(".super-code");
        let store =
            Store::open(place::locate(&folder, None, Some(&fake.path("store"))).unwrap()).unwrap();
        let before = store.master(1).unwrap().unwrap();
        let mut add = fake
            .command(&["master", "add", "1", "Late", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // Fill more than the pipe can buffer. The reader has loaded its
        // master and started reading, but still needs EOF to proceed.
        let mut input = add.stdin.take().unwrap();
        input.write_all(b"Old assignment").unwrap();
        input.write_all(&vec![b' '; 2 * 1024 * 1024]).unwrap();
        fake.stdout_of(&["master", "stop", "1"]);
        fake.stdout_of(&["master", "resume", "1", "--release-stop"]);
        drop(input);
        let result = add.wait_with_output().unwrap();
        assert!(!result.status.success(), "{result:?}");
        assert!(crate::support::stderr_of(&result).contains("paused during assignment"));
        assert!(!fake.job_file("").exists());

        // A pause after the last CLI check must also roll back the job
        // allocation itself, even when the master is open again.
        let assignment = Assignment {
            master: 1,
            label: "Late".into(),
            request: "Old assignment".into(),
            config: before.config.clone(),
        };
        let path = fake.job_file("").display().to_string();
        let error = store
            .assign_job_if_current("1", &path, &assignment, &before)
            .unwrap_err();
        assert!(error.to_string().contains("hold changed"));
        assert!(store.assignments(1).unwrap().is_empty());
        assert!(store.job("1").unwrap().is_none());
        let fresh = ["master", "add", "1", "Late", "Current assignment"];
        assert_eq!(report(&fake, &fresh)["job"], "1");
        assert_eq!(report(&fake, &fresh)["job"], "1");
        assert_eq!(fake.read_job("prompt.md"), "Current assignment\n");
        assert_eq!(fake.calls(), 0);
    }
}

#[test]
fn a_packet_only_block_does_not_hide_a_paused_sibling_from_the_master() {
    for url in [
        None,
        database::server().map(|s| s.new_database("paused_sibling")),
    ] {
        database::record_new_fakes_in(url.as_deref());
        let fake = crate::master::project();
        database::record_new_fakes_in(None);
        job::edit_table(&fake, &[("on_block: request", "on_block: packet")]);
        fake.stdout_of(&["master", "start", "Build a greeting and notes"]);
        fake.stdout_of(&["master", "add", "1", "App", "Create both files"]);
        fake.write_job("brief.md", "Build a greeting and notes");
        fake.write_job("orchestrators.txt", "label=Greeting\nlabel=Notes\n");
        fake.packets("new");
        for id in ["o1", "o2"] {
            fake.write_packet(id, VALIDATION);
        }
        fake.packets("ready");
        stdout(fake.in_packet("o1", &["check", "block", "M1", "--reason", "cannot pass"]));
        let snapshot = || report(&fake, &["master", "status", "1"])["jobs"][0].clone();
        assert_eq!(snapshot()["next"], "super-code packets start 1");
        fake.set(
            "stdout",
            r#"{"type":"result","session_id":"lead","result":"Checked"}"#,
        );
        fake.set("stdout-2", QUOTA);
        fake.set(
            "stdout-4",
            r#"{"type":"result","session_id":"owner-one","result":"In progress"}"#,
        );
        fake.set(
            "stdout-6",
            r#"{"type":"result","session_id":"final","result":"Done"}"#,
        );
        // The outer wait bounds each lead turn. The lead must collect the
        // packet even if its checks take longer than one polling interval.
        fake.set(
            "act",
            r#"set -eu
case "$SUPER_CODE_RUN" in
  1|3|5)
    super-code packets start 1 > "$FAKE_STATE/start-$SUPER_CODE_RUN"
    super-code packets wait 1 > "$FAKE_STATE/wait-$SUPER_CODE_RUN" ;;
  6)
    echo hello > out.txt
    super-code check fail N1 --reason 'no notes' > "$FAKE_STATE/check"
    super-code check done >> "$FAKE_STATE/check" ;;
esac"#,
        );
        fake.stdout_of(&["master", "launch", "1"]);
        fake.wait_for_runs_to_end();
        let first = events(&fake.read_state("start-1"));
        assert!(first[0]["run"].is_null() && first[0]["tree"].is_null());
        assert_eq!(first[1]["run"], 2);
        assert!(!fake.path("work-super-code/1/o1").exists());
        let paused = snapshot();
        assert_eq!(paused["stage"], "paused", "{paused}");
        assert_eq!(paused["interruption"]["run"], 2);
        assert_eq!(paused["downtime"]["agent"], 2);
        assert_eq!(paused["downtime"]["reason"], "capacity");
        assert!(paused["downtime"]["paused_at"].is_string());
        assert_eq!(paused["supervise"], "super-code master launch 1 --retry 1");
        assert_has(
            &fake.stdout_of(&["watch", "--once"]),
            &[
                "job=1 status=paused",
                "o1:blocked,o2:paused",
                "agent=2 paused_at=",
            ],
        );
        fake.stdout_of(&["master", "stop", "1"]);
        let held = snapshot();
        assert!(held["next"].is_null() && held["supervise"].is_null());
        let waiting = fake.stdout_of(WAIT);
        assert!(waiting.contains("master has paused") && !waiting.contains("packets start"));
        fake.stdout_of(&["master", "resume", "1", "--release-stop"]);
        let retry = || {
            fake.stdout_of(&["master", "launch", "1", "--retry", "1"]);
            fake.wait_for_runs_to_end();
        };
        retry();
        assert_eq!(fake.record("3")["resumed_from"], 1);
        assert_eq!(fake.record("4")["resumed_from"], 2);
        assert_has(
            &fake.read_state("wait-3"),
            &["agent=1 resumed_from=1", "agent=2 resumed_from=2"],
        );
        assert!(
            fake.call(4)
                .0
                .windows(2)
                .any(|args| args == ["--resume", "owner-one"])
        );
        let unfinished = snapshot();
        assert_eq!(unfinished["lead_agent"], 1);
        assert_eq!(unfinished["packets"][1]["agent"], 2);
        assert_eq!(unfinished["packets"][1]["run"], 4);
        assert!(unfinished["downtime"].is_null());
        assert_eq!(unfinished["stage"], "failed", "{unfinished}");
        assert_eq!(
            unfinished["supervise"],
            "super-code master launch 1 --retry 1"
        );
        retry();
        assert_has(
            &fake.read_state("wait-5"),
            &[
                "o2 status=done_with_shortfalls run=6",
                "agent=2 resumed_from=4",
            ],
        );
        let blocked = snapshot();
        assert_eq!(blocked["stage"], "blocked", "{blocked}");
        assert!(blocked["next"].is_null() && blocked["supervise"].is_null());
        assert_eq!(blocked["packets"][0]["status"], "blocked");
        assert_eq!(blocked["packets"][1]["status"], "done_with_shortfalls");
        assert_eq!(blocked["packets"][1]["tree"], first[1]["tree"]);
        fake.rejects(&["master", "launch", "1", "--retry", "1"], "blocked");
        assert_eq!(fake.calls(), 6);
        fake.rejects(&["packets", "merge", "1"], "o1 is blocked");
    }
}

#[test]
fn a_rejected_native_resume_cannot_spend_the_final_attempt() {
    let fake = packet();
    let first = fake.start_job();
    assert!(fake.stdout_of(WAIT).contains("status=unfinished"));
    fake.set("stdout-2", QUOTA);
    fake.start_job();
    assert!(fake.stdout_of(WAIT).contains("interruption=capacity"));
    fake.set(
        "stdout-3",
        r#"{"type":"result","is_error":true,"result":"Session not found."}"#,
    );
    fake.start_job();
    assert!(
        fake.call(3)
            .0
            .windows(2)
            .any(|args| args == ["--resume", "owner-one"])
    );
    assert!(
        fake.stdout_of(WAIT)
            .contains("interruption=session_expired")
    );
    assert_eq!(report(&fake, &["resume", "1"])["stage"], "paused");
    let continued = fake.start_job();
    assert_eq!(continued[0].1, first[0].1);
    assert_eq!(fake.record("4")["resumed_from"], 3);
    assert!(!fake.call(4).0.iter().any(|arg| arg == "--resume"));
    assert!(fake.stdout_of(WAIT).contains("status=unfinished"));
    fake.rejects(&["packets", "start", "1"], "2 orchestrators");
    assert_eq!(fake.calls(), 4);
}

#[test]
fn a_database_pause_preserves_the_owners_checkout_and_review_round() {
    let fake = packet();
    fake.set(
        "stdout",
        r#"{"type":"result","session_id":"owner-one","result":"Done"}"#,
    );
    fake.set(
        "act",
        r#"set -eu
case "$SUPER_CODE_RUN" in
  1)
    printf '%s\n' '{"type":"system","subtype":"init","session_id":"owner-one"}'
    echo draft > out.txt
    super-code check pattern freehand --step 4 --reason 'one file' > "$FAKE_STATE/pattern"
    super-code check run > "$FAKE_STATE/round"
    super-code pause database > "$FAKE_STATE/pause" ;;
  2)
    grep -q draft out.txt
    super-code check run > "$FAKE_STATE/rechecked"
    echo hello > out.txt
    super-code check fail N1 --reason 'no notes' > "$FAKE_STATE/judged"
    super-code check done >> "$FAKE_STATE/judged" ;;
esac"#,
    );
    let first = fake.start_job();
    let paused = fake.stdout_of(WAIT);
    assert_has(
        &paused,
        &["o1 status=paused", "interruption=database", "agent=1"],
    );
    assert!(fake.read_state("round").contains("M1 failed 1 round"));
    let pattern = || fake.query::<String>("SELECT decision FROM packet WHERE id='o1'");
    let recorded = pattern();
    assert!(recorded[0].contains("freehand"));
    assert_eq!(report(&fake, &["resume", "1"])["stage"], "paused");
    let resumed = fake.start_job();
    assert_eq!(resumed[0].1, first[0].1);
    assert!(
        fake.call(2)
            .0
            .windows(2)
            .any(|args| args == ["--resume", "owner-one"])
    );
    let finished = fake.stdout_of(WAIT);
    assert_has(
        &finished,
        &["o1 status=done_with_shortfalls", "agent=1 resumed_from=1"],
    );
    assert!(
        fake.read_state("rechecked")
            .contains("Not counted: the work has not changed since round 1.")
    );
    assert_eq!(pattern(), recorded);
    let downtime = events(&fake.stdout_of(&["downtime", "1"]));
    assert_eq!(downtime.len(), 1);
    assert_eq!(downtime[0]["packet"], "o1");
    assert_eq!(downtime[0]["reason"], "database");
    assert_eq!(downtime[0]["resumed_by"], 2);
}

#[test]
fn a_default_launch_skips_exhausted_packets_without_a_previous_lead() {
    let fake = crate::master::project();
    fake.stdout_of(&["master", "start", "Build two features"]);
    fake.stdout_of(&["master", "add", "1", "First", "First feature"]);
    fake.stdout_of(&["master", "add", "1", "Second", "Second feature"]);
    fake.write_job("brief.md", "Build a greeting");
    fake.write_job("orchestrators.txt", "label=Greeting\n");
    fake.packets("new");
    fake.write_packet("o1", VALIDATION);
    fake.packets("ready");
    for _ in 0..2 {
        fake.start_job();
        assert!(fake.stdout_of(WAIT).contains("status=unfinished"));
    }
    let status = report(&fake, &["master", "status", "1"]);
    assert_eq!(status["jobs"][0]["stage"], "blocked");
    fake.rejects(&["master", "launch", "1", "--retry", "1"], "blocked");
    let next = report(&fake, &["master", "launch", "1"]);
    fake.wait_for_runs_to_end();
    assert!(next["jobs"][0]["lead"].is_null(), "{next}");
    assert_eq!(next["jobs"][1]["lead"], 3);
    assert_eq!(fake.calls(), 3);
}

#[test]
fn a_failed_continuation_keeps_the_worker_paused_until_it_completes() {
    let fake = packet();
    fake.set(
        "stdout-2",
        r#"{"type":"result","session_id":"incomplete","result":"Paused"}"#,
    );
    fake.set(
        "stdout-3",
        r#"{"type":"result","is_error":true,"result":"Could not continue"}"#,
    );
    fake.set(
        "act",
        r#"case "$SUPER_CODE_RUN" in
  1)
    super-code run --tier small "Write" > "$FAKE_STATE/worker"
    super-code run --resume 2 --summary </dev/null > "$FAKE_STATE/tried"
    super-code check fail N1 --reason "no notes" > "$FAKE_STATE/failed" 2>&1
    super-code check done > "$FAKE_STATE/done" 2>&1 ;;
  2)
    echo hello > out.txt
    touch partial
    super-code pause database ;;
esac"#,
    );
    fake.start_job();
    assert_has(&fake.stdout_of(WAIT), &["status=paused", "resume_failed"]);
    assert_eq!(fake.record("3")["status"], "failed");
    assert_eq!(fake.record("3")["interruption"], "resume_failed");
    assert_has(&fake.read_state("done"), &["run 3", "paused"]);
    fake.rejects(&["packets", "merge", "1"], "paused");
    fake.set(
        "act",
        r#"case "$SUPER_CODE_RUN" in
  4)
    super-code run --resume 3 --summary </dev/null > "$FAKE_STATE/resumed" 2>&1
    super-code check fail N1 --reason "no notes" >/dev/null
    super-code check done >/dev/null ;;
  5)
    rm partial ;;
esac"#,
    );
    fake.start_job();
    let result = fake.stdout_of(WAIT);
    assert!(
        result.contains("status=done_with_shortfalls"),
        "{result} {}",
        fake.read_state("resumed")
    );
    assert_eq!(fake.record("5")["resumed_from"], 3);
    fake.packets("merge");
    assert!(!fake.path("work-super-code/1/merged/partial").exists());
}
