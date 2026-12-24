//! Provides interrupted job trials, to support reliable recovery so that
//! owners keep every agent's work and only retry the unfinished stage.

mod cleanup;
mod routing;
mod validation;

use std::fs;

use super::master::report;
use crate::support::job::{VALIDATION, commit_base, finish, packets_of, project};
use crate::support::{Fake, assert_has, events, wait_until};

const WAIT: &[&str] = &["packets", "wait", "1", "--timeout", "120"];
const QUOTA: &str =
    r#"{"type":"result","is_error":true,"session_id":"owner-one","result":"Usage limit reached"}"#;

fn packet() -> Fake {
    let fake = project();
    fake.write_job("orchestrators.txt", "label=Greeting\n");
    fake.packets("new");
    fake.write_packet("o1", VALIDATION);
    fake.packets("ready");
    commit_base(&fake);
    fake
}

#[test]
fn an_immediate_judgement_checks_the_private_tree_and_survives_launch_and_wait() {
    for database in [
        None,
        crate::support::database::server().map(|s| s.new_database("immediate")),
    ] {
        crate::support::database::record_new_fakes_in(database.as_deref());
        let fake = packet();
        crate::support::database::record_new_fakes_in(None);
        fake.set(
            "act",
            r#"set -e
echo hello > out.txt
super-code check fail N1 --reason 'no notes' > "$FAKE_STATE/judged" 2>&1
super-code check done >> "$FAKE_STATE/judged" 2>&1"#,
        );
        let launched = fake.packets("start");
        let waited = fake.stdout_of(WAIT);
        assert!(
            waited.contains("o1 status=done_with_shortfalls run=1"),
            "{launched}\n{waited}\n{}",
            fake.read_state("judged")
        );
        assert!(!fake.project_file("out.txt").exists());
        fake.packets("merge");
        assert_eq!(fake.git("show super-code/1/merged:out.txt"), "hello\n");
    }
}

#[test]
fn quota_pauses_do_not_spend_retries_or_relaunch_completed_siblings() {
    let fake = crate::support::job::ready(VALIDATION);
    commit_base(&fake);
    // Registration order is fixed, but the two vendor processes can
    // reach the fixture in either order. Limit only the intended owner.
    fake.set("quota", QUOTA);
    fake.set(
        "act",
        r#"if [ "${SUPER_CODE_PACKET##*/}" = o1 ]; then
        echo progress >> draft
        if [ -s "$FAKE_STATE/quota" ]; then cp "$FAKE_STATE/quota" "$FAKE_STATE/stdout-${FAKE_CALL##*-}"; fi
    fi"#,
    );
    let first = fake.start_job();
    finish(&fake, "o2", &first[1], "hello\n");
    let waited = fake.stdout_of(WAIT);
    assert_has(
        &waited,
        &[
            "o1 status=paused run=1",
            "claude failed session=",
            "interruption=capacity",
            "owner-one",
            "super-code downtime 1",
            "super-code packets start 1 --fresh",
        ],
    );
    fake.rejects(&["packets", "merge", "1"], "paused");
    let second = fake.start_job();
    assert_eq!(first[1], second[1]);
    assert_eq!(fake.record("3")["resumed_from"], 1);
    assert_has(
        &fake.call(3).1,
        &[
            "Continue the same packet",
            "super-code downtime 1",
            "super-code pause database",
            "super-code run --resume",
        ],
    );
    assert!(
        fake.call(3)
            .0
            .windows(2)
            .any(|args| args == ["--resume", "owner-one"])
    );
    assert!(fake.stdout_of(WAIT).contains("status=paused"));
    fake.set("quota", "");
    let third = fake.start_job();
    assert_eq!(third[1], first[1]);
    assert_eq!(third[0].1, first[0].1);
    assert_eq!(
        fs::read_to_string(third[0].1.join("draft")).unwrap(),
        "progress\n".repeat(3)
    );
    assert_eq!(fake.record("4")["resumed_from"], 3);
    finish(&fake, "o1", &third[0], "hello\n");
    assert!(!fake.stdout_of(WAIT).contains("status=paused"));
    fake.packets("merge");
    assert_eq!(
        fake.git("show super-code/1/merged:draft"),
        "progress\n".repeat(3)
    );
    let all = events(&fake.stdout_of(&["sessions", "1"]));
    assert_eq!(all.len(), 4);
    assert_eq!(all[0]["session_id"], "owner-one");
}

#[test]
fn a_spent_sibling_does_not_prevent_resuming_an_owner_in_a_fresh_session() {
    let fake = crate::support::job::ready(VALIDATION);
    commit_base(&fake);
    fake.start_job();
    fake.stdout_of(WAIT);
    fake.set("quota", QUOTA);
    fake.set(
        "act",
        r#"if [ "${SUPER_CODE_PACKET##*/}" = o2 ]; then
        cp "$FAKE_STATE/quota" "$FAKE_STATE/stdout-${FAKE_CALL##*-}"
    fi"#,
    );
    let previous = fake.start_job();
    let text = fake.stdout_of(WAIT);
    assert_has(
        &text,
        &[
            "o1 status=unfinished",
            "o2 status=paused",
            "packets start 1",
        ],
    );
    let saved = report(&fake, &["resume", "1"]);
    assert_eq!(saved["stage"], "paused");
    assert_eq!(saved["next"], "super-code packets start 1");
    assert_has(
        &fake.stdout_of(&["watch", "--once"]),
        &["job=1 status=paused", "o1:unfinished,o2:paused"],
    );
    fake.set("act", "true");
    let next = packets_of(&fake.stdout_of(&["packets", "start", "1", "--fresh"]));
    fake.wait_for_runs_to_end();
    assert_eq!(previous[0], next[0]);
    assert_eq!(previous[1].1, next[1].1);
    assert_eq!(fake.calls(), 5);
    assert_eq!(fake.record("3")["resumed_from"], 1);
    assert_eq!(fake.record("5")["resumed_from"], 4);
    assert!(!fake.call(5).0.iter().any(|s| s == "--resume"));
    assert!(fake.stdout_of(WAIT).contains("o2 status=unfinished"));
    let spent = report(&fake, &["resume", "1"]);
    assert_eq!(spent["stage"], "blocked");
    assert!(spent["next"].is_null());
    fake.rejects(&["packets", "start", "1"], "2 orchestrators");
    assert_eq!(fake.calls(), 5);
}

#[test]
fn stopping_an_already_judged_job_prevents_a_later_merge() {
    let fake = packet();
    let started = fake.start_job();
    finish(&fake, "o1", &started[0], "hello\n");
    fake.stdout_of(WAIT);
    fake.packets("stop");
    fake.rejects(&["packets", "merge", "1"], "stopped");
    assert!(fake.stdout_of(WAIT).contains("stopped by the person"));
    assert!(started[0].1.join("out.txt").is_file());
}

#[test]
fn losing_the_launcher_does_not_spend_a_retry_even_before_the_first_packet() {
    for id in ["o1", "o2"] {
        interrupted_launch(id);
    }
}

fn interrupted_launch(id: &str) {
    let fake = crate::support::job::ready(VALIDATION);
    commit_base(&fake);
    // Hold the launcher just before the selected owner starts.
    let file = fake.job_file(&format!("{id}/run.jsonl"));
    let fifo = std::process::Command::new("mkfifo")
        .arg(&file)
        .status()
        .unwrap();
    assert!(fifo.success());
    let mut starter = fake.spawn_super_code(&["packets", "start", "1"]);
    wait_until("packet opens its log", || {
        fake.job_file(&format!("{id}/prompt.md")).exists()
    });
    starter.kill().unwrap();
    starter.wait().unwrap();
    fs::remove_file(file).unwrap();
    fake.wait_for_runs_to_end();
    fake.rejects(
        &["packets", "wait", "1", "--timeout", "0"],
        "only missing work",
    );
    let owners = fake.start_job();
    assert_eq!(owners[0].0, 1);
    assert_eq!(owners[1].0, 2);
    assert_eq!(fake.calls(), 2);
    fake.stdout_of(WAIT);
    assert_eq!(fake.start_job()[0].0, 3);
}

#[test]
fn the_parent_can_recover_a_finished_cleanup_without_paying_for_it_twice() {
    let fake = crate::support::job::merged(VALIDATION, &[]);
    fake.set("hold", "");
    let mut parent = fake.spawn_super_code(&["packets", "verify", "1"]);
    wait_until("cleanup identifies itself", || {
        events(&fake.stdout_of(&["sessions", "1"]))
            .iter()
            .any(|run| {
                run["purpose"] == "code-clean-orchestration" && run["session_id"].is_string()
            })
    });
    parent.kill().unwrap();
    parent.wait().unwrap();
    fake.rejects(&["clean", "1"], "still working");
    fake.release();
    fake.wait_for_runs_to_end();
    let result = fake.stdout_of(&["clean", "1"]);
    assert_has(
        &result,
        &[
            "orchestrator",
            "run 3",
            "How would you like to finish job 1?",
        ],
    );
    assert_eq!(fake.calls(), 3);
    assert!(!fake.job_file("clean/pending-run.json").exists());
}

#[test]
fn a_full_context_gets_a_fresh_session_and_a_list_of_the_previous_workers() {
    let fake = packet();
    fake.set(
        "act",
        r#"case "$SUPER_CODE_RUN" in
    1) super-code run --tier standard "write greetings" > "$FAKE_STATE/worker" ;;
    2) echo hello > out.txt ;;
esac"#,
    );
    fake.set("stdout-1", r#"{"type":"result","session_id":"full","is_error":true,"result":"context_length_exceeded"}"#);
    fake.set(
        "stdout-2",
        r#"{"type":"result","session_id":"author","result":"Created the greeting"}"#,
    );
    let first = fake.start_job();
    let waited = fake.stdout_of(WAIT);
    assert_has(
        &waited,
        &[
            "status=paused",
            "context",
            "full",
            "author",
            "super-code sessions 1",
        ],
    );
    let second = fake.start_job();
    assert_eq!(second[0].1, first[0].1);
    let (args, prompt) = fake.call(3);
    assert!(!args.iter().any(|arg| arg == "--resume"));
    assert_has(
        &prompt,
        &["super-code sessions", "super-code show", "author", "full"],
    );
    let worker = fake.record("2");
    assert_eq!(worker["final_message"], "Created the greeting");
    assert_eq!(worker["parent"], 1);
    assert_eq!(fake.record("3")["resumed_from"], 1);
    assert!(second[0].1.join("out.txt").is_file());
}

#[test]
fn an_interrupted_child_stops_blocking_its_owner_after_the_worker_continues() {
    let fake = packet();
    fake.set(
        "act",
        r#"case "$SUPER_CODE_RUN" in
    1) super-code run --tier standard "write greetings" > "$FAKE_STATE/worker" ;;
    2) echo started > draft ;;
    3) super-code run --resume 2 </dev/null > "$FAKE_STATE/resumed" ;;
esac"#,
    );
    fake.set("stdout-2", QUOTA);
    let first = fake.start_job();
    let waited = fake.stdout_of(WAIT);
    assert_has(&waited, &["status=paused", "capacity", "owner-one"]);
    let next = packets_of(&fake.packets("start"));
    assert_eq!(first[0].1, next[0].1);
    assert_eq!(
        fs::read_to_string(next[0].1.join("draft")).unwrap(),
        "started\n"
    );
    assert!(fake.stdout_of(WAIT).contains("status=unfinished"));
    assert_eq!(fake.record("4")["resumed_from"], 2);
}

#[test]
fn a_worker_cannot_resume_another_packet_or_claim_its_owner() {
    let fake = crate::support::job::ready(VALIDATION);
    commit_base(&fake);
    let first = fake.start_job();
    let call = |args: &[&str]| crate::support::job::as_orchestrator(&fake, "o1", first[0].0, args);
    crate::support::rejected(
        call(&["run", "--resume", "2", "steal"]),
        "outside this packet",
    );
    crate::support::rejected(
        call(&["run", "--purpose", "code-orchestration", "steal"]),
        "packets start",
    );
    assert_eq!(events(&fake.stdout_of(&["sessions", "1"])).len(), 2);
}

#[test]
fn a_lost_session_can_be_replaced_explicitly_without_changing_its_assignment() {
    let fake = project();
    fake.set("stdout-1", r#"{"type":"result","result":"prepared"}"#);
    fake.stdout_of(&["run", "--tier", "standard", "start"]);
    fake.stdout_of(&["run", "--resume", "1", "--fresh", "continue"]);
    let second = fake.record("2");
    assert_eq!(second["resumed_from"], 1);
    assert_eq!(second["purpose"], "tier-standard");
    assert_eq!(second["cwd"], fake.record("1")["cwd"]);
    let (args, prompt) = fake.call(2);
    assert!(!args.iter().any(|arg| arg == "--resume"));
    assert_has(&prompt, &["super-code show 1", "continue"]);
}

#[test]
fn quota_during_ready_preserves_fitted_packets_and_requires_no_global_reset() {
    let fake = crate::support::job::written(VALIDATION);
    fake.write_config(
        "prompt",
        "default: {base: {checks: {goal: [major, 'Goal?']}}}\nvendors: {}",
    );
    fake.set("stdout-2", QUOTA);
    let message = fake.refused(&["packets", "ready", "1"], 1);
    assert_has(
        &message,
        &["capacity", "run 2", "super-code packets ready 1"],
    );
    assert_eq!(fake.stdout_of(&["halt", "show"]), "");
    let first = fake.read_job("o1/fitted.md");
    fake.packets("ready");
    assert_eq!(fake.calls(), 3);
    assert_eq!(fake.read_job("o1/fitted.md"), first);
}

#[test]
fn verification_refuses_replaced_checks_and_a_merge_from_an_earlier_attempt() {
    let fake = packet();
    fake.start_job();
    fake.stdout_of(WAIT);
    fake.packets("merge");
    let resume = || report(&fake, &["resume", "1"]);
    assert_eq!(resume()["next"], "super-code packets start 1");
    let watch = fake.stdout_of(&["watch", "--once"]);
    assert_has(&watch, &["job=1 status=failed", "o1:unfinished"]);
    let second = fake.start_job();
    finish(&fake, "o1", &second[0], "hello\n");
    fake.stdout_of(WAIT);
    fake.rejects(&["packets", "verify", "1"], "it is not merged");
    fake.packets("merge");
    assert_eq!(resume()["next"], "super-code packets verify 1");
    let check = VALIDATION.replace("grep -q hello out.txt", "touch unexpected");
    fake.write_job("o1/validation.yaml", &check);
    let error = fake.refused(&["packets", "verify", "1"], 1);
    assert_eq!(fake.stdout_of(&["halt", "show"]), "");
    assert_has(&error, &["validation-changed", "o1/validation.yaml"]);
    assert!(!fake.path("work-super-code/1/merged/unexpected").exists());
}

#[test]
fn an_interrupted_fix_is_completed_before_checks_can_accept_its_partial_work() {
    let check = VALIDATION.replace(
        "grep -q hello out.txt",
        r#"test "${PWD##*/}" != merged || grep -q fixed out.txt"#,
    );
    let fake = crate::support::job::merged(&check, &[]);
    fake.set("act", "echo fixed > out.txt");
    fake.set("stdout-3", QUOTA);
    let error = fake.refused(&["packets", "verify", "1"], 1);
    assert_has(
        &error,
        &["run 3", "capacity", "super-code packets verify 1"],
    );
    assert_eq!(fake.calls(), 3);
    fake.rejects(
        &["run", "--resume", "3", "--fresh", "bypass"],
        "super-code packets verify 1",
    );
    assert_eq!(fake.calls(), 3);
    fake.rejects(&["packets", "merge", "1"], "packets verify 1");
    fake.rejects(&["packets", "remove", "1"], "packets verify 1");
    assert_eq!(
        fs::read_to_string(fake.path("work-super-code/1/merged/out.txt")).unwrap(),
        "fixed\n"
    );
    fake.set(
        "act",
        r#"case "$(cat)" in
        *"make the merged work"*) echo ' and finished' >> out.txt ;;
    esac"#,
    );
    fake.packets("verify");
    assert_eq!(fake.record("4")["resumed_from"], 3);
    assert_eq!(fake.record("4")["step"], "mend");
    assert_eq!(
        fake.git("show super-code/1/result:out.txt"),
        "fixed\n and finished\n"
    );
}
