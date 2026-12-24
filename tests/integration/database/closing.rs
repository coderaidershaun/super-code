//! Provides races at vendor exit, to support reliable pauses so that a late
//! request reaches the transcript, command exit and downtime together.

use std::process::{Child, Stdio};
use std::time::Duration;

use rustix::process::{Pid, test_kill_process};
use super_code::store::{NewRun, Store, place};
use super_code::vendors::Interruption;
use super_code::vendors::event::{Outcome, Status, Usage};

use super::{RUN, SETTINGS};
use crate::support::{Fake, database::server, events, job, only, rejected, stdout, wait_until};

const PAUSES: [(&str, &str, &str); 2] = [
    (
        "close_run",
        "database",
        "UPDATE run SET interruption = 'database' WHERE id = 1 AND status = 'running' AND interruption IS NULL",
    ),
    (
        "close_master",
        "stopped",
        "UPDATE master SET stopped = true, generation = generation + 1 WHERE id = 1",
    ),
];

fn running(url: Option<&str>, master: bool) -> (Fake, Child) {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    if let Some(url) = url {
        fake.write(SETTINGS, format!("project: closing\nurl: {url}\n"));
    }
    if master {
        job::commit_base(&fake);
        fake.stdout_of(&["master", "start", "Prepare release"]);
        fake.stdout_of(&["master", "add", "1", "Release", "Prepare notes"]);
    }
    fake.set("hold", "");
    fake.set(
        "stdout-1",
        "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"during-close\"}\n",
    );
    let mut child = fake
        .command(RUN)
        .env("SUPER_CODE_JOB", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_until("the recorder has written its last vendor event", || {
        assert!(child.try_wait().unwrap().is_none());
        fake.calls() == 1
            && fake
                .stdout_of(&["show", "1", "--events"])
                .contains("during-close")
    });
    (fake, child)
}

fn assert_paused(fake: &Fake, child: Child, reason: &str) {
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stdout = events(std::str::from_utf8(&output.stdout).unwrap());
    let result = only(&stdout, "result");
    assert_eq!(result["status"], "killed");
    assert_eq!(result["interruption"], reason);
    assert_eq!(result["exit_code"], 0);
    assert_eq!(result["session_id"], "during-close");
    let stored = events(&fake.stdout_of(&["show", "1", "--events"]));
    assert_eq!(only(&stored, "result"), result);
    let row = fake.record("1");
    for field in ["status", "interruption", "session_id", "exit_code"] {
        assert_eq!(row[field], result[field], "{field}");
    }
    let pauses = events(&fake.stdout_of(&["downtime", "1"]));
    assert_eq!(pauses.len(), 1);
    assert_eq!(pauses[0]["reason"], reason);
    assert_eq!(pauses[0]["paused_at"], row["ended_at"]);
}

#[test]
fn sqlite_accepts_a_pause_while_the_vendor_exits() {
    for (_, reason, sql) in PAUSES {
        let (fake, mut child) = running(None, reason == "stopped");
        let db = rusqlite::Connection::open(fake.path("store/runs.db")).unwrap();
        db.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert_eq!(db.execute(sql, []).unwrap(), 1);
        let pid = Pid::from_raw(fake.read_state("pids").trim().parse().unwrap()).unwrap();
        fake.release();
        wait_until("the recorder reaps its successful vendor", || {
            assert!(child.try_wait().unwrap().is_none());
            test_kill_process(pid) == Err(rustix::io::Errno::SRCH)
        });
        db.execute_batch("COMMIT").unwrap();
        assert_paused(&fake, child, reason);
    }
}

#[test]
fn postgres_serializes_the_result_with_a_run_or_master_pause() {
    let Some(server) = server() else { return };
    for (name, reason, sql) in PAUSES {
        let url = server.new_database(name);
        let (fake, mut child) = running(Some(&url), reason == "stopped");
        let mut db = server.client(name);
        let mut tx = db.transaction().unwrap();
        assert_eq!(tx.execute(sql, &[]).unwrap(), 1);
        // The recorder's last poll cannot see the pending change. Wait for
        // the closing transaction to reach the lock before accepting it.
        let mut observer = server.client(name);
        let pid: i32 = tx.query_one("SELECT pg_backend_pid()", &[]).unwrap().get(0);
        fake.release();
        wait_until("the recorder waits for the pause decision", || {
            assert!(child.try_wait().unwrap().is_none());
            observer.query_one(
                "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid)))",
                &[&pid],
            ).unwrap().get(0)
        });
        tx.commit().unwrap();
        assert_paused(&fake, child, reason);
    }
}

#[test]
fn a_partial_close_preserves_recorded_progress_in_the_row_and_event() {
    for url in
        std::iter::once(None).chain(server().map(|db| Some(db.new_database("partial_close"))))
    {
        let fake = Fake::without_vendor();
        if let Some(url) = url {
            fake.write(SETTINGS, format!("project: partial\nurl: {url}\n"));
        }
        let folder = fake.project_file(".super-code");
        let location = place::locate(&folder, None, Some(&fake.path("store"))).unwrap();
        let store = Store::open(location).unwrap();
        for output in [None, Some(0)] {
            partial_close(&store, output);
        }
    }
}

// The test owns the live recorder. It can delay the close without relying
// on how many CLI calls fit between two recorder polls.
fn begin_turn(store: &Store) -> i64 {
    store
        .start_run(&NewRun {
            purpose: "ask-claude",
            label: None,
            config: "default",
            config_file: "built-in",
            overridden: None,
            skills: &[],
            skills_version: None,
            vendor: "claude",
            model: "configured",
            effort: "low",
            inexact: None,
            prompt: "task",
            cwd: ".",
            command: &[],
            session: None,
            resumed_from: None,
            parent: None,
            step: None,
            skills_from: "config",
            role: None,
            why: None,
            job: None,
            packet: None,
        })
        .unwrap()
}

#[test]
fn a_repeated_pause_keeps_the_original_reason_and_blocks_children_before_close() {
    for url in std::iter::once(None).chain(server().map(|db| Some(db.new_database("repeat_pause"))))
    {
        let fake = Fake::without_vendor();
        if let Some(url) = url {
            fake.write(SETTINGS, format!("project: repeated\nurl: {url}\n"));
        }
        let folder = fake.project_file(".super-code");
        let location = place::locate(&folder, None, Some(&fake.path("store"))).unwrap();
        let store = Store::open(location).unwrap();
        let id = begin_turn(&store);
        let call = |args: &[&str]| {
            let mut command = fake.super_code(args);
            command.env("SUPER_CODE_RUN", id.to_string());
            command
        };
        let report = || stdout(call(&["pause", "database"]));
        let first = report();
        assert_eq!(report(), first);
        rejected(call(&["pause", "access"]), "already");
        rejected(call(&["run", "--purpose", "ask-claude", "extra"]), "paused");
        store
            .finish_run(
                id,
                Status::Completed,
                Some(0),
                Duration::ZERO,
                &Outcome::default(),
            )
            .unwrap();
        let row = store.run(Some(id)).unwrap();
        assert_eq!(row.status, "killed");
        assert_eq!(row.interruption, Some(Interruption::Database));
    }
}

fn partial_close(store: &Store, output: Option<u64>) {
    let run = begin_turn(store);
    store
        .note_session(
            run,
            &Outcome {
                session_id: Some("original".into()),
                native_session_ids: vec!["child".into()],
                model: Some("reported".into()),
                ..Outcome::default()
            },
        )
        .unwrap();
    store
        .note_turns(
            run,
            &Usage {
                input_tokens: Some(100),
                output_tokens: Some(12),
                ..Usage::default()
            },
        )
        .unwrap();
    let partial = Outcome {
        interruption: Some(Interruption::Database),
        usage: Usage {
            output_tokens: output,
            ..Usage::default()
        },
        ..Outcome::default()
    };
    assert!(
        store
            .finish_run(run, Status::Running, None, Duration::ZERO, &partial)
            .is_err()
    );
    assert!(store.events_after(run, 0).unwrap().is_empty());
    store
        .finish_run(run, Status::Killed, None, Duration::from_secs(1), &partial)
        .unwrap();
    let first = store.events_after(run, 0).unwrap();
    assert_eq!(first.len(), 1);
    let result: serde_json::Value = serde_json::from_str(&first[0].1).unwrap();
    assert_eq!(result["session_id"], "original");
    assert_eq!(result["model"], "reported");
    assert_eq!(result["interruption"], "database");
    assert_eq!(result["usage"]["input_tokens"], 100);
    assert_eq!(result["usage"]["output_tokens"], output.unwrap_or(12));

    // A late reporter and a replay must both leave the first committed result intact.
    let late = Outcome {
        session_id: Some("late".into()),
        ..Outcome::default()
    };
    store.note_session(run, &late).unwrap();
    store
        .finish_run(run, Status::Completed, Some(0), Duration::ZERO, &late)
        .unwrap();
    let row = store.run(Some(run)).unwrap();
    assert_eq!(row.session_id.as_deref(), Some("original"));
    assert_eq!(row.model_reported.as_deref(), Some("reported"));
    assert_eq!(row.native_session_ids, ["child"]);
    assert_eq!(row.tokens_input, Some(100));
    assert_eq!(row.tokens_output, result["usage"]["output_tokens"].as_i64());
    assert_eq!(row.tokens_from.as_deref(), Some("turns"));
    assert_eq!(row.status, "killed");
    assert_eq!(store.events_after(run, 0).unwrap(), first);
}
