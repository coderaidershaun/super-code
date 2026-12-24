//! Provides shutdown and reconnect trials, to support safe recovery so that
//! a stopped job cannot leave writers running or start another one.

mod worker;

use std::fs;

use crate::support::database::{record_new_fakes_in, server};
use crate::support::job::{
    CONFIG, VALIDATION, act, commit_base, merged, packets_of, project, ready, written,
};
use crate::support::{Fake, assert_has, events, rejected, wait_until};

const WAIT: &[&str] = &["packets", "wait", "1", "--timeout", "15"];
const WORK: &[&str] = &["run", "--purpose", "ask-claude", "write"];
const JOB: (&str, &str) = ("SUPER_CODE_JOB", "1");

fn assignment() -> Fake {
    let fake = Fake::without_vendor();
    fake.install("claude");
    fake.write_config(
        "default",
        &format!("{CONFIG}code-lead: {{ vendor: claude, model: sonnet, effort: high }}\n"),
    );
    commit_base(&fake);
    fake.stdout_of(&["master", "start", "Request"]);
    fake.stdout_of(&["master", "add", "1", "Greeting", "Write a greeting"]);
    fake.write_job("brief.md", "Create a single draft.\n");
    fake.write_job("orchestrators.txt", "label=Greeting\n");
    fake
}

#[test]
fn a_job_can_stop_even_before_the_first_packet() {
    let fake = assignment();
    assert_eq!(fake.packets("stop"), "stopped job=1 packets=-\n");
    assert!(fake.stdout_of(WAIT).contains("stopped by the person"));
    fake.stdout_of(&["master", "launch", "1"]);
    assert_eq!(fake.calls(), 0);
    let mut late = fake.super_code(WORK);
    late.envs([JOB]);
    rejected(late, "stopped");
}

#[test]
fn stopping_does_not_report_a_pending_launcher_as_drained() {
    let fake = ready(VALIDATION);
    commit_base(&fake);
    let log = fake.job_file("o1/run.jsonl");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&log)
            .status()
            .unwrap()
            .success()
    );
    let mut launcher = fake.spawn_super_code(&["packets", "start", "1"]);
    wait_until(
        "the launcher holds the job before its first registration",
        || fake.job_file("o1/prompt.md").is_file(),
    );
    for action in ["stop", "wait"] {
        fake.rejects(
            &["packets", action, "1", "--timeout", "0"],
            "holds the job folder",
        );
    }
    let draining = fake.stdout_of(&["watch", "--once"]);
    launcher.kill().unwrap();
    launcher.wait().unwrap();
    assert_has(&draining, &["job=1 status=stopping"]);
    assert!(fake.stdout_of(WAIT).contains("stopped by the person"));
    assert_eq!(fake.calls(), 0);
}

#[test]
fn resuming_cannot_revive_a_planner_that_never_registered() {
    for database in [None, server().map(|s| s.new_database("old_launch"))] {
        record_new_fakes_in(database.as_deref());
        let fake = assignment();
        record_new_fakes_in(None);
        fake.write_config("default", &format!("{CONFIG}code-lead: {{ vendor: claude, model: sonnet, effort: high, skills: [test-kinds] }}\n"));
        fake.set("stdout", "");
        fake.install_super_skills();
        fs::rename(fake.path("bin/super-skills"), fake.path("bin/library")).unwrap();
        // Pause inside the detached child, after spawn but before admission.
        fake.set("hold", "");
        fake.install_script(
            "super-skills",
            r#"#!/bin/sh
touch "$FAKE_STATE/preparing"
while [ -f "$FAKE_STATE/hold" ]; do sleep 0.05; done
exec library "$@"
"#,
        );
        let launch = &["master", "launch", "1"];
        let mut parent = fake.spawn_super_code(launch);
        wait_until("the detached planner is preparing its skills", || {
            fake.path("state/preparing").is_file()
        });
        parent.kill().unwrap();
        parent.wait().unwrap();
        fake.stdout_of(&["master", "stop", "1"]);
        fake.stdout_of(&["master", "resume", "1", "--release-stop"]);
        fake.release();
        wait_until("the old launch is refused", || {
            fake.read_job("plan/run.stderr")
                .contains("predates a master stop")
        });
        assert_eq!(fake.calls(), 0);
        assert!(fake.stdout_of(&["sessions", "1"]).is_empty());
        fake.stdout_of(launch);
        fake.wait_for_runs_to_end();
        assert_eq!(fake.calls(), 1);
    }
}

#[test]
fn cleanup_stops_recorded_workers_even_without_a_process_list() {
    for database in [None, server().map(|s| s.new_database("clean_worker"))] {
        record_new_fakes_in(database.as_deref());
        let fake = merged(VALIDATION, &[]);
        record_new_fakes_in(None);
        fake.install_script("ps", "#!/bin/sh\nexit 127\n");
        act(
            &fake,
            r#"super-code run --tier small --label lingers "Wait" >/dev/null 2>&1 &
            worker=$!
            until test -f "$FAKE_STATE/worker"; do kill -0 "$worker" || exit 1; sleep 0.1; done"#,
            r#"echo "$SUPER_CODE_RUN" > "$FAKE_STATE/worker"
            while [ -d "$FAKE_STATE" ]; do sleep 0.1; done"#,
        );
        let report = fake.packets("verify");
        assert!(report.contains("Stopped: 1 agent run(s)"), "{report}");
        let id = fake.read_state("worker");
        assert_eq!(fake.record(id.trim())["status"], "killed");
        assert!(
            fake.stdout_of(&["show", id.trim(), "--events"])
                .contains("clean-up orchestrator ended")
        );
    }
}

#[test]
fn master_pauses_keep_the_tree_and_do_not_exhaust_the_orchestrator() {
    for database in [None, server().map(|s| s.new_database("master_pause"))] {
        record_new_fakes_in(database.as_deref());
        let fake = assignment();
        record_new_fakes_in(None);
        fake.install_super_skills();
        fake.packets("new");
        fake.write_packet("o1", VALIDATION);
        fake.packets("ready");
        fake.set("act", "echo progress >> draft");
        fake.set("hold", "");
        let mut tree = None;
        for n in 1..=3 {
            let started = packets_of(&fake.packets("start"));
            let (run, checkout) = &started[0];
            let file = checkout.join("draft");
            if let Some(prior) = tree {
                assert_eq!(checkout, &prior);
            }
            tree = Some(checkout.clone());
            wait_until("the owner has written to its tree", || {
                fs::read_to_string(&file).is_ok_and(|text| text == "progress\n".repeat(n))
            });
            fake.stdout_of(&["master", "stop", "1"]);
            let record = fake.record(&run.to_string());
            assert_eq!(record["status"], "killed");
            assert_eq!(record["interruption"], "stopped");
            let mut late = fake.super_code(WORK);
            late.envs([JOB]);
            rejected(late, "master");
            fake.stdout_of(&["master", "resume", "1", "--release-stop"]);
            assert!(fake.stdout_of(WAIT).contains("status=paused"));
        }
        fake.release();
        fake.start_job();
        assert!(fake.stdout_of(WAIT).contains("status=unfinished"));
        fake.start_job();
        assert!(fake.stdout_of(WAIT).contains("That has happened 2 times"));
    }
}

#[test]
fn a_vendor_cannot_write_until_the_store_has_saved_its_pid() {
    let fake = project();
    fake.stdout_of(&["watch", "--once"]);
    let db = rusqlite::Connection::open(fake.path("store/runs.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER refuse_pid BEFORE UPDATE OF vendor_pid ON run
        BEGIN SELECT RAISE(ABORT, 'cannot save PID'); END;",
    )
    .unwrap();
    fake.rejects(WORK, "cannot save PID");
    assert_eq!(fake.calls(), 0);
    fake.stdout_of(&["watch", "--once"]);
    assert_eq!(fake.record("1")["status"], "killed");
}

#[test]
fn stop_drains_judged_owners_and_job_workers_before_reporting_success() {
    for database in [None, server().map(|s| s.new_database("stop_running"))] {
        record_new_fakes_in(database.as_deref());
        let fake = ready(VALIDATION);
        record_new_fakes_in(None);
        commit_base(&fake);
        fake.set("hold", "");
        fake.set(
            "act",
            r#"set -e
if [ "${SUPER_CODE_PACKET##*/}" = o1 ]; then
  echo hello > out.txt
  super-code check fail N1 --reason 'no notes'
  super-code check done
  touch "$FAKE_STATE/judged"
fi"#,
        );
        let launched = packets_of(&fake.packets("start"));
        let mut worker = fake.spawn_with(WORK, &[JOB]);
        wait_until("the judged owner and worker stay live", || {
            fake.path("state/judged").is_file() && fake.calls() == 3
        });
        assert!(
            fake.packets("show")
                .contains("o1 status=done_with_shortfalls")
        );
        let stop = fake.packets("stop");
        let sessions = events(&fake.stdout_of(&["sessions", "1"]));
        fake.release();
        assert!(!worker.wait().unwrap().success());
        assert_eq!(stop, "stopped job=1 packets=o2\n");
        assert!(
            sessions.iter().all(|s| s["status"] == "killed"),
            "{sessions:?}"
        );
        let report = fake.stdout_of(WAIT);
        assert_has(
            &report,
            &["o1 status=done_with_shortfalls", "stopped by the person"],
        );
        assert_eq!(
            fs::read_to_string(launched[0].1.join("out.txt")).unwrap(),
            "hello\n"
        );
        let mut late = fake.super_code(WORK);
        late.envs([JOB]);
        rejected(late, "stopped");
        assert_eq!(fake.calls(), 3);
        fake.rejects(&["packets", "merge", "1"], "stopped");
    }
}

#[test]
fn an_orphaned_tool_reserves_the_job_after_both_parent_processes_exit() {
    for database in [None, server().map(|s| s.new_database("orphan_group"))] {
        record_new_fakes_in(database.as_deref());
        let fake = ready(VALIDATION);
        record_new_fakes_in(None);
        fake.set("hold", "");
        fake.install_script(
            "claude",
            r#"#!/bin/sh
cat >/dev/null
echo $$ > "$FAKE_STATE/pids"
parent=$$
(
  while kill -0 "$parent" 2>/dev/null; do sleep 0.05; done
  touch "$FAKE_STATE/orphan"
  while [ -f "$FAKE_STATE/hold" ]; do sleep 0.05; done
) </dev/null >/dev/null 2>&1 &
touch "$FAKE_STATE/spawned"
while [ -d "$FAKE_STATE" ] && [ ! -f "$FAKE_STATE/exit" ]; do sleep 0.05; done
"#,
        );
        let packet = fake.job_file("o1");
        let mut recorder = fake.spawn_with(
            WORK,
            &[JOB, ("SUPER_CODE_PACKET", packet.to_str().unwrap())],
        );
        wait_until("the vendor has started a tool", || {
            fake.path("state/spawned").is_file()
        });
        recorder.kill().unwrap();
        recorder.wait().unwrap();
        fake.set("exit", "");
        wait_until("the vendor leaves a tool behind", || {
            fake.path("state/orphan").is_file()
        });
        assert!(
            fake.stdout_of(&["watch", "--once"])
                .contains("recorder=missing")
        );
        fake.rejects(
            &["message", "1", "Are you still there?"],
            "lost its recorder",
        );
        assert!(fake.stdout_of(&["inbox", "--peek", "1"]).is_empty());
        fake.rejects(&["packets", "stop", "1", "--timeout", "0"], "run 1");
        let draining = fake.stdout_of(&["watch", "--once"]);
        assert_has(
            &draining,
            &[
                "job=1 packet=o1",
                "recorder=missing",
                "job=1 status=stopping",
            ],
        );
        fake.rejects(
            &["packets", "wait", "1", "--timeout", "0"],
            "still stopping",
        );
        assert_eq!(fake.record("1")["status"], "running");
        fake.release();
        assert!(fake.stdout_of(WAIT).contains("stopped by the person"));
        let run = fake.record("1");
        assert_eq!(run["status"], "killed");
        assert!(run["ended_at"].is_null());
        assert!(run["duration_ms"].is_number(), "{run}");
        assert_eq!(run["elapsed_ms"], fake.record("1")["elapsed_ms"]);
    }
}

#[test]
fn an_interrupted_database_write_cannot_stop_only_half_the_packets() {
    let fake = ready(VALIDATION);
    let db = rusqlite::Connection::open(fake.path("store/runs.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER refuse_stop BEFORE UPDATE OF status ON packet
        WHEN NEW.id = 'o2' AND NEW.status = 'stopped'
        BEGIN SELECT RAISE(ABORT, 'stop interrupted'); END;",
    )
    .unwrap();
    fake.rejects(&["packets", "stop", "1"], "stop interrupted");
    rejected(
        fake.in_packet("o1", &["check", "block", "M1", "--reason", "grep is gone"]),
        "stop interrupted",
    );
    assert_eq!(
        fake.query::<String>("SELECT status FROM job"),
        ["confirmed"]
    );
    assert_eq!(
        fake.query::<String>("SELECT status FROM packet"),
        ["confirmed", "confirmed"]
    );
    assert_eq!(
        fake.query::<i64>("SELECT count(*) FROM job WHERE stop_reason IS NOT NULL"),
        [0]
    );
    assert_eq!(
        fake.query::<i64>("SELECT count(*) FROM check_record WHERE result = 'blocked'"),
        [0]
    );
    db.execute_batch("DROP TRIGGER refuse_stop").unwrap();
    assert_eq!(fake.packets("stop"), "stopped job=1 packets=o1,o2\n");
    fake.rejects(&["packets", "ready", "1"], "stopped");
}

#[test]
fn stop_reaches_a_prompt_check_while_ready_holds_the_job_lock() {
    let fake = written(VALIDATION);
    fake.write_config(
        "prompt",
        "default: {base: {checks: {goal: [major, 'Goal?']}}}\nvendors: {}",
    );
    fake.set("hold", "");
    let mut preparing = fake.spawn_super_code(&["packets", "ready", "1"]);
    wait_until("the prompt check starts", || fake.calls() == 1);
    fake.packets("stop");
    fake.release();
    assert!(!preparing.wait().unwrap().success());
    assert_eq!(fake.record("1")["status"], "killed");
    assert_eq!(fake.stdout_of(&["halt", "show"]), "");
    assert!(fake.stdout_of(WAIT).contains("stopped by the person"));
    fake.rejects(&["packets", "ready", "1"], "stopped");
}

#[test]
fn a_provider_disconnect_keeps_the_checkout_and_does_not_spend_a_retry() {
    let fake = project();
    fake.write_job("orchestrators.txt", "label=Greeting\n");
    fake.packets("new");
    fake.write_packet("o1", VALIDATION);
    fake.packets("ready");
    commit_base(&fake);
    fake.set("act", "echo progress >> draft");
    fake.set("stdout", r#"{"type":"result","is_error":true,"session_id":"writer","result":"API Error: Connection reset by peer"}"#);
    let mut previous = None;
    for n in 1..=3 {
        let current = fake.start_job();
        if let Some(tree) = previous {
            assert_eq!(current[0].1, tree);
            assert!(
                fake.call(n)
                    .0
                    .windows(2)
                    .any(|args| args == ["--resume", "writer"])
            );
        }
        let report = fake.stdout_of(WAIT);
        assert_has(
            &report,
            &["status=paused", "network", "super-code packets start 1"],
        );
        assert_eq!(
            fs::read_to_string(current[0].1.join("draft")).unwrap(),
            "progress\n".repeat(n)
        );
        previous = Some(current[0].1.clone());
    }
    assert_eq!(fake.stdout_of(&["halt", "show"]), "");
}

#[test]
fn a_failed_cleanup_drains_its_workers_and_keeps_their_edits_for_recovery() {
    let fake = merged(VALIDATION, &[]);
    fake.set("quota", r#"{"type":"result","is_error":true,"session_id":"cleanup","result":"Usage limit reached"}"#);
    act(
        &fake,
        r#"super-code run --tier small --label lingers "Wait" >/dev/null 2>&1 &
        worker=$!
        until test -f "$FAKE_STATE/worker"; do kill -0 "$worker" || exit 1; sleep 0.05; done
        cp "$FAKE_STATE/quota" "$FAKE_STATE/stdout-${FAKE_CALL##*-}""#,
        r#"echo progress > unfinished
        echo "$SUPER_CODE_RUN" > "$FAKE_STATE/worker"
        while [ -d "$FAKE_STATE" ]; do sleep 0.05; done"#,
    );
    let error = fake.refused(&["packets", "verify", "1"], 1);
    assert_has(&error, &["capacity", "super-code clean 1"]);
    assert_eq!(
        fake.record(fake.read_state("worker").trim())["status"],
        "killed"
    );
    assert_eq!(
        fs::read_to_string(fake.path("work-super-code/1/merged/unfinished")).unwrap(),
        "progress\n"
    );
    fake.set("act", "cat unfinished > \"$FAKE_STATE/preserved\"");
    fake.stdout_of(&["clean", "1"]);
    assert_eq!(fake.read_state("preserved"), "progress\n");
}

#[test]
fn a_delayed_initial_launch_cannot_take_a_revised_lead_checkpoint() {
    let fake = assignment();
    fake.write_config("default", &format!("{CONFIG}code-lead: {{ vendor: claude, model: sonnet, effort: high, skills: [test-kinds] }}\n"));
    fake.set(
        "stdout",
        &crate::support::streams::claude_stream("Read the new instructions."),
    );
    fake.install_super_skills();
    fs::rename(fake.path("bin/super-skills"), fake.path("bin/library")).unwrap();
    fake.install_script(
        "super-skills",
        r#"#!/bin/sh
if [ "$2" != head ]; then exec library "$@"; fi
if mkdir "$FAKE_STATE/first" 2>/dev/null; then
    gate=first
else
    gate=second
    mkdir "$FAKE_STATE/second"
fi
while [ -d "$FAKE_STATE" ] && [ ! -f "$FAKE_STATE/go-$gate" ]; do sleep 0.05; done
exec library "$@"
"#,
    );
    let mut parent = fake.spawn_super_code(&["master", "launch", "1"]);
    wait_until("initial lead is preparing", || {
        fake.path("state/first").is_dir()
    });
    parent.kill().unwrap();
    parent.wait().unwrap();
    let mut revised = fake.spawn_super_code(&[
        "master",
        "launch",
        "1",
        "--retry",
        "1",
        "--instruction",
        "Include a farewell",
    ]);
    wait_until("revised lead is preparing", || {
        fake.path("state/second").is_dir()
    });
    fake.set("go-first", "");
    wait_until("initial launch is rejected", || {
        fake.read_job("plan/run.stderr")
            .contains("another launch replaced")
    });
    assert_eq!(fake.calls(), 0);
    fake.set("go-second", "");
    assert!(revised.wait().unwrap().success());
    fake.wait_for_runs_to_end();
    assert_eq!(fake.calls(), 1);
    assert!(fake.call(1).1.contains("Include a farewell"));
}
