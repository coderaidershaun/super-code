//! Provides trials of loss-note replay, to support resuming one interrupted
//! session so that the first session ID and a single stop survive another failure.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::json;

use super::{PASSWORD, RUN, SETTINGS};
use crate::support::database::server;
use crate::support::{Fake, events, only, stderr_of, wait_until};
use super_code::store::{Store, place};

const SESSION: &str = "saved-from-the-first-line";

fn new_session() -> Fake {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.set(
        "stdout-1",
        &format!("{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"{SESSION}\"}}\n"),
    );
    fake
}

fn store(fake: &Fake) -> Store {
    let folder = fake.project_file(".super-code");
    Store::open(place::locate(&folder, None, Some(&fake.path("store"))).unwrap()).unwrap()
}

fn loss_note(folder: PathBuf) -> (PathBuf, String) {
    let notes: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("store-lost-")
        })
        .map(|entry| entry.path())
        .collect();
    assert_eq!(notes.len(), 1, "{notes:?}");
    let path = notes.into_iter().next().unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let body = fs::read_to_string(&path).unwrap();
    assert!(body.contains(SESSION), "{body}");
    assert!(!body.contains("subtype"), "{body}");
    (path, body)
}

pub(super) fn assert_lost(fake: &Fake, session: &str) {
    let row = fake.record("1");
    assert_eq!(row["status"], "killed");
    assert_eq!(row["interruption"], "store_lost");
    assert_eq!(row["session_id"], session);
    assert!(row["ended_at"].is_string());
    assert!(row["duration_ms"].as_i64().unwrap() >= 0);
    assert_eq!(row["elapsed_ms"], row["duration_ms"]);
    let stream = events(&fake.stdout_of(&["show", "1", "--events"]));
    assert!(
        only(&stream, "error")["message"]
            .as_str()
            .unwrap()
            .contains("could not be reached")
    );
    let end = only(&stream, "result");
    assert_eq!(stream.last(), Some(end));
    for field in ["run", "session_id", "status", "interruption", "duration_ms"] {
        assert_eq!(row[field], end[field], "{field}");
    }
    assert_eq!(row["tokens_input"], end["usage"]["input_tokens"]);
    let halts = fake.stdout_of(&["halt", "show"]);
    assert_eq!(halts.matches("halt=store-lost ").count(), 1, "{halts}");
    assert!(!halts.contains(session), "{halts}");
    assert!(
        fake.refused(&["run", "--resume", "1", "too soon"], 3)
            .contains("store-lost")
    );
    assert_eq!(fake.calls(), 1);
}

fn resume_after_repair(fake: &Fake) {
    let db = store(fake);
    let halt = db.open_halt().unwrap().unwrap();
    assert!(db.clear_halt(halt.id).unwrap());
    fake.stdout_of(&["run", "--resume", "1", "continue"]);
    assert_eq!(fake.record("2")["resumed_from"], 1);
    assert!(
        fake.call(2)
            .0
            .windows(2)
            .any(|args| args == ["--resume", SESSION])
    );
}

fn billed_reply(flush: bool, total: f64) -> String {
    let mut output = String::new();
    let mut usage = json!({
        "input_tokens": 500, "output_tokens": 20, "cache_read_input_tokens": 91,
        "cache_creation_input_tokens": 6, "output_tokens_details": {"thinking_tokens": 4}
    });
    if flush {
        // The rejected line contains no session. The next two lines are
        // already in the pipe and the result only updates the output count.
        let metadata = json!({"type":"system","subtype":"init","model":PASSWORD});
        usage["output_tokens"] = json!(15);
        let call = json!({"type":"assistant", "session_id":SESSION,
            "message":{"id":"last", "usage":usage, "content":[{"type":"text","text":PASSWORD}]}});
        output = format!("{metadata}\n{call}\n");
        usage = json!({"output_tokens":20});
    }
    let result = json!({"type":"result","session_id":SESSION,"total_cost_usd":total,
                        "usage":usage,"result":PASSWORD});
    format!("{output}{result}\n")
}

fn assert_spend(fake: &Fake, run: &str, source: &str) {
    let row = fake.record(run);
    assert_eq!(row["interruption"], "store_lost");
    assert_eq!(row["tokens_from"], source);
    assert_eq!(row["session_id"], SESSION);
    assert!(row["final_message"].is_null());
    let recorded = fake.stdout_of(&["show", run, "--events"]);
    assert!(!recorded.contains(PASSWORD));
    let stream = events(&recorded);
    let end = only(&stream, "result");
    assert_eq!(end["session_id"], SESSION);
    assert!(end["final_message"].is_null());
    for (field, count) in [
        ("input", 500),
        ("output", 20),
        ("cache_read", 91),
        ("cache_write", 6),
        ("reasoning", 4),
    ] {
        assert_eq!(row[format!("tokens_{field}")], count, "{field}");
        assert_eq!(end["usage"][format!("{field}_tokens")], count, "{field}");
    }
    assert!((row["cost_usd"].as_f64().unwrap() - 0.04).abs() < 1e-10);
    assert_eq!(end["cost_usd"], row["cost_usd"]);
}

fn reject_raw(db: &mut postgres::Client) {
    db.batch_execute(
        "CREATE OR REPLACE FUNCTION cancel_write() RETURNS trigger LANGUAGE plpgsql AS
         $$ BEGIN RAISE query_canceled; END $$;
         CREATE TRIGGER canceled BEFORE INSERT ON raw_line FOR EACH ROW EXECUTE FUNCTION cancel_write()",
    ).unwrap();
}

#[test]
fn recovery_waits_for_an_unconfirmed_vendor_before_publishing_the_loss() {
    let Some(server) = server() else { return };
    let url = server.new_database("pending_vendor");
    let fake = new_session();
    fake.set("stdout-1", &billed_reply(true, 0.04));
    fake.write(SETTINGS, format!("project: pending\nurl: {url}\n"));
    let observer = store(&fake);
    reject_raw(&mut server.client("pending_vendor"));
    fake.refused(RUN, 3);
    let (note, body) = loss_note(fake.project_file(".super-code"));

    // Model a failed shutdown without leaving a real vendor running. This
    // stand-in waits for EOF and must never receive a signal from recovery.
    let mut writer = std::process::Command::new("cat")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut loss: serde_json::Value = serde_json::from_str(&body).unwrap();
    loss["unconfirmed_vendor"] = writer.id().into();
    fs::write(&note, format!("{loss}\n")).unwrap();
    let error = fake.refused(&["run", "--resume", "1", "too soon"], 3);
    assert!(error.contains("vendor group is still present"), "{error}");
    assert!(note.exists());
    assert_eq!(observer.run(Some(1)).unwrap().status, "running");
    assert!(writer.try_wait().unwrap().is_none());
    let boot: Option<String> = server
        .client("pending_vendor")
        .query_one("SELECT boot_id FROM run WHERE id = 1", &[])
        .unwrap()
        .get(0);
    if let Some((host, _)) = boot.as_deref().and_then(|id| id.rsplit_once(':')) {
        // A later boot can reuse exactly the same PID for a different task.
        loss["boot"] = format!("{host}:earlier").into();
        fs::write(&note, format!("{loss}\n")).unwrap();
        observer.close_abandoned_runs().unwrap();
        assert!(!note.exists());
        assert!(writer.try_wait().unwrap().is_none());
    }
    assert!(writer.wait().unwrap().success());
    observer.close_abandoned_runs().unwrap();
    assert!(!note.exists());
    assert_lost(&fake, SESSION);
    assert_spend(&fake, "1", "turns");
}

#[test]
fn postgres_replays_a_rejected_result_or_flushed_tally_without_billing_a_prior_turn() {
    let Some(server) = server() else { return };
    let url = server.new_database("lost_spend");
    let mut db = server.client("lost_spend");
    for (project, flush, resumed) in [
        ("resultonly", false, false),
        ("flushed", true, false),
        ("continued", true, true),
    ] {
        let fake = new_session();
        fake.write(SETTINGS, format!("project: {project}\nurl: {url}\n"));
        let observer = store(&fake);
        let (run, command) = if resumed {
            fake.set("stdout-1", &billed_reply(false, 0.06));
            fake.stdout_of(RUN);
            ("2", &["run", "--resume", "1", "continue"][..])
        } else {
            ("1", RUN)
        };
        reject_raw(&mut db);
        fake.set(
            &format!("stdout-{run}"),
            &billed_reply(flush, if resumed { 0.10 } else { 0.04 }),
        );
        fake.refused(command, 3);
        let (note, body) = loss_note(fake.project_file(".super-code"));
        assert!(!body.contains(PASSWORD));
        db.batch_execute("DROP TRIGGER canceled ON raw_line")
            .unwrap();
        observer.close_abandoned_runs().unwrap();
        assert!(!note.exists());
        let source = if flush { "turns" } else { "end" };
        assert_spend(&fake, run, source);
        // Replaying after a lost acknowledgement cannot add a second charge.
        fs::write(note, body).unwrap();
        observer.close_abandoned_runs().unwrap();
        assert_spend(&fake, run, source);
    }
}

#[test]
fn a_held_sibling_reconciles_the_loss_and_stops_without_an_observer() {
    let Some(server) = server() else { return };
    let url = server.new_database("sibling_loss");
    let fake = new_session();
    fake.write(SETTINGS, format!("project: siblings\nurl: {url}\n"));
    fake.set("hold", "");
    fake.set(
        "stdout-1",
        "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"sibling\"}\n",
    );
    fake.set("stdout-2", &billed_reply(true, 0.04));
    let mut sibling = fake
        .command(RUN)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut db = server.client("sibling_loss");
    wait_until("first recorder is holding the vendor", || {
        assert!(sibling.try_wait().unwrap().is_none());
        fake.calls() == 1
            && db
                .query_opt("SELECT 1 FROM run WHERE session_id = 'sibling'", &[])
                .unwrap()
                .is_some()
    });
    reject_raw(&mut db);
    fake.refused(RUN, 3);
    // No Store open, watch refresh, status command or database query can
    // publish the pending halt for the first recorder during this wait.
    let start = Instant::now();
    wait_until("sibling receives the loss on its own halt poll", || {
        assert!(start.elapsed() < Duration::from_secs(30));
        sibling.try_wait().unwrap().is_some()
    });
    let ended = sibling.wait_with_output().unwrap();
    assert_eq!(ended.status.code(), Some(3), "{ended:?}");
    assert!(stderr_of(&ended).contains("store-lost"));
    assert_eq!(fake.record("1")["status"], "killed");
    assert_spend(&fake, "2", "turns");
    assert_eq!(fake.calls(), 2);
}

#[test]
fn postgres_access_denied_on_the_first_line_keeps_the_vendor_session() {
    let Some(server) = server() else { return };
    let url = server.new_database("access_denied");
    let fake = new_session();
    fake.write(SETTINGS, format!("project: denied\nurl: {url}\n"));
    let observer = store(&fake);
    let mut db = server.client("access_denied");
    db.batch_execute(
        "CREATE FUNCTION deny() RETURNS trigger LANGUAGE plpgsql AS
         $$ BEGIN RAISE insufficient_privilege USING MESSAGE = 'private diagnostic'; END $$;
         CREATE TRIGGER denied BEFORE INSERT ON raw_line FOR EACH ROW EXECUTE FUNCTION deny()",
    )
    .unwrap();
    let error = fake.refused(RUN, 3);
    assert!(error.contains("no permission"));
    assert!(!error.contains("private diagnostic"));
    let (note, body) = loss_note(fake.project_file(".super-code"));
    assert!(!body.contains("private diagnostic"));
    db.batch_execute("DROP TRIGGER denied ON raw_line").unwrap();
    // Represent an observer which checked for notes just before the writer
    // published one. Its next refresh can reconcile the loss without reopening.
    let pending = note.with_extension("pending");
    fs::rename(&note, &pending).unwrap();
    observer.close_abandoned_runs().unwrap();
    assert_eq!(
        observer
            .run(Some(1))
            .unwrap()
            .interruption
            .unwrap()
            .as_str(),
        "abandoned"
    );
    fs::rename(pending, &note).unwrap();
    observer.close_abandoned_runs().unwrap();
    assert_eq!(observer.open_halt().unwrap().unwrap().code, "store-lost");
    assert_lost(&fake, SESSION);
    assert!(!note.exists());
    // The replayer could have died just after COMMIT, before removing the note.
    let old = json!({"run":1, "seconds":42.0, "cause":"lost", "session":SESSION});
    fs::write(note, format!("{body}{old}\n1\t42\tlegacy note\n")).unwrap();
    assert_lost(&fake, SESSION);
    resume_after_repair(&fake);
}

#[test]
fn postgres_rejected_first_writes_keep_the_session_and_omit_server_diagnostics() {
    let Some(server) = server() else { return };
    let url = server.new_database("rejected_writes");
    let mut db = server.client("rejected_writes");
    for (index, condition) in [
        "query_canceled",
        "read_only_sql_transaction",
        "io_error",
        "disk_full",
        "lock_not_available",
        "serialization_failure",
        "out_of_memory",
    ]
    .iter()
    .enumerate()
    {
        let fake = new_session();
        fake.write(SETTINGS, format!("project: rejected{index}\nurl: {url}\n"));
        let observer = store(&fake);
        db.batch_execute(&format!(
            "CREATE OR REPLACE FUNCTION reject_write() RETURNS trigger LANGUAGE plpgsql AS
             $$ BEGIN RAISE {condition} USING MESSAGE = '{PASSWORD}'; END $$;
             CREATE TRIGGER reject_write BEFORE INSERT ON raw_line
             FOR EACH ROW EXECUTE FUNCTION reject_write()",
        ))
        .unwrap();
        let error = fake.refused(RUN, 3);
        assert!(!error.contains(PASSWORD), "{condition}");
        let (note, body) = loss_note(fake.project_file(".super-code"));
        assert!(!body.contains(PASSWORD), "{condition}");
        db.batch_execute("DROP TRIGGER reject_write ON raw_line")
            .unwrap();
        observer.close_abandoned_runs().unwrap();
        assert!(!note.exists(), "{condition}");
        assert_lost(&fake, SESSION);
        assert!(!fake.stdout_of(&["halt", "show"]).contains(PASSWORD));
        if *condition == "query_canceled" {
            resume_after_repair(&fake);
        }
    }
}

#[test]
fn sqlite_lock_timeout_and_a_failed_replay_keep_one_stop_and_one_result() {
    let fake = new_session();
    fake.set("stdout-1", &billed_reply(true, 0.04));
    fake.set(
        "act",
        r#"while [ ! -f "$FAKE_STATE/go" ]; do sleep 0.05; done"#,
    );
    let mut command = fake.command(RUN);
    command.stdout(Stdio::null()).stderr(Stdio::piped());
    let run = command.spawn().unwrap();
    wait_until("registered vendor", || fake.calls() == 1);
    let db = rusqlite::Connection::open(fake.path("store/runs.db")).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    fake.set("go", "");
    let output = run.wait_with_output().unwrap();
    db.execute_batch("ROLLBACK").unwrap();
    assert!(!output.status.success());
    let error = stderr_of(&output);
    assert!(error.contains("locked"), "{error}");
    let (note, body) = loss_note(fake.path("store"));
    assert!(!body.contains(PASSWORD));
    db.execute_batch(
        "CREATE TRIGGER refuse_loss BEFORE INSERT ON event
         WHEN json_extract(NEW.body, '$.type') = 'result'
         BEGIN SELECT RAISE(ABORT, 'replay failed'); END;",
    )
    .unwrap();
    fake.rejects(&["halt", "show"], "replay failed");
    assert!(note.exists());
    assert_eq!(fake.query::<String>("SELECT status FROM run"), ["running"]);
    assert_eq!(fake.query::<i64>("SELECT COUNT(*) FROM halt"), [0]);
    assert_eq!(fake.query::<i64>("SELECT COUNT(*) FROM event"), [1]);
    db.execute_batch("DROP TRIGGER refuse_loss").unwrap();
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| assert_eq!(store(&fake).halts(true).unwrap().len(), 1));
        }
    });
    assert!(!note.exists());
    assert_lost(&fake, SESSION);
    assert_spend(&fake, "1", "turns");
    resume_after_repair(&fake);
}
