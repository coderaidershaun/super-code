//! Provides interrupted job trials, to support reliable recovery so that
//! owners keep every agent's work and only retry the unfinished stage.

use std::fs;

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
            "capacity",
            "owner-one",
            "super-code packets start 1",
        ],
    );
    fake.rejects(&["packets", "merge", "1"], "paused");
    let second = fake.start_job();
    assert_eq!(first[1], second[1]);
    assert_eq!(fake.record("3")["resumed_from"], 1);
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
fn an_interrupted_child_pauses_its_unfinished_owner_but_not_the_next_attempt() {
    let fake = packet();
    fake.set(
        "act",
        r#"case "$SUPER_CODE_RUN" in
    1) super-code run --tier standard "write greetings" > "$FAKE_STATE/worker" ;;
    2) echo started > draft ;;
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
    let second = fake.start_job();
    finish(&fake, "o1", &second[0], "hello\n");
    fake.stdout_of(WAIT);
    fake.rejects(&["packets", "verify", "1"], "it is not merged");
    fake.packets("merge");
    let check = VALIDATION.replace("grep -q hello out.txt", "touch unexpected");
    fake.write_job("o1/validation.yaml", &check);
    let error = fake.refused(&["packets", "verify", "1"], 3);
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

#[test]
fn cleanup_keeps_an_interrupted_checkout_and_resumes_before_delivery() {
    let fake = crate::support::job::merged(VALIDATION, &[]);
    fake.set(
        "act",
        r#"case "$(cat)" in
        *"You are the clean-up orchestrator"*)
            echo progress > notes
            cp "$FAKE_STATE/quota" "$FAKE_STATE/stdout-${FAKE_CALL##*-}" ;;
    esac"#,
    );
    fake.set("quota", QUOTA);
    let error = fake.refused(&["packets", "verify", "1"], 1);
    assert_has(&error, &["capacity", "super-code clean 1"]);
    fake.rejects(&["packets", "remove", "1"], "super-code clean 1");
    let last = fake.calls();
    fake.rejects(
        &["run", "--resume", &last.to_string(), "bypass"],
        "super-code clean 1",
    );
    assert_eq!(fake.calls(), last);
    assert_eq!(
        fs::read_to_string(fake.path("work-super-code/1/merged/notes")).unwrap(),
        "progress\n"
    );
    // On re-entry a vendor can reject its old session. Another explicit
    // attempt must be able to start fresh without dropping the edit.
    fake.set("act", "true");
    fake.set(
        &format!("stdout-{}", last + 1),
        r#"{"type":"result","is_error":true,"result":"Session not found."}"#,
    );
    fake.rejects(&["clean", "1"], "super-code clean 1");
    assert!(fake.call(last + 1).0.iter().any(|a| a == "--resume"));
    let last = last + 1;
    fake.set(
        "act",
        r#"cat notes > "$FAKE_STATE/continued"
cat notes >> out.txt
rm notes
super-code clean keep --concern ergonomics --message "Add notes" > "$FAKE_STATE/kept""#,
    );
    let report = fake.stdout_of(&["clean", "1"]);
    assert_eq!(fake.record(&(last + 1).to_string())["resumed_from"], last);
    assert!(!fake.call(last + 1).0.iter().any(|a| a == "--resume"));
    assert_eq!(fake.read_state("continued"), "progress\n");
    assert_eq!(
        fake.git("show super-code/1/result:out.txt"),
        "hello\nprogress\n"
    );
    assert_has(&report, &["How would you like to finish job 1?"]);
}

#[test]
fn interrupted_conflict_resolution_keeps_the_index_and_resumes_the_same_checkout() {
    let fake = crate::support::job::merged_with_mode(VALIDATION, &[], "commit");
    fake.commit("out.txt", "theirs\n", "theirs");
    crate::support::job::act(&fake, "", "echo 'theirs' > out.txt");
    fake.set("stdout-4", QUOTA);
    let message = fake.refused(&["packets", "verify", "1"], 1);
    assert_has(&message, &["run 4", "capacity", "super-code clean 1"]);
    let previous = fake.record("4");
    let checkout = std::path::Path::new(previous["cwd"].as_str().unwrap());
    assert_eq!(
        fs::read_to_string(checkout.join("out.txt")).unwrap(),
        "theirs\n"
    );
    assert_eq!(fake.git("log --format=%s"), "theirs\nbase\n");
    fake.set("act", "echo hello >> out.txt");
    assert_has(
        &fake.stdout_of(&["clean", "1"]),
        &["an agent resolved conflicts in out.txt"],
    );
    let run = fake.record("5");
    assert_eq!(run["resumed_from"], 4);
    assert_eq!(run["cwd"], previous["cwd"]);
    assert_eq!(fake.read("out.txt"), "theirs\nhello\n");
    assert!(!checkout.exists());
}

#[test]
fn cleanup_refuses_a_changed_validation_even_after_the_build_commit() {
    let fake = crate::support::job::merged_with_mode(VALIDATION, &[], "none");
    fake.packets("verify");
    let last = fake.calls();
    fake.write_job(
        "o1/validation.yaml",
        &VALIDATION.replace("grep -q hello out.txt", "touch changed"),
    );
    let refused = fake.refused(&["clean", "1"], 3);
    assert_has(&refused, &["validation-changed"]);
    assert_eq!(fake.calls(), last);
}
