//! Provides tests of Postgres isolation and failures, to support private project
//! records so that a lost database stops the run without exposing credentials.

mod closing;
mod confirmation;
mod recovery;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Stdio;
use std::time::Instant;

use crate::support::database::server;
use crate::support::{Fake, assert_has, stderr_of, wait_until};

const PASSWORD: &str = "pw-never-shown";
const SETTINGS: &str = ".super-code/database.yaml";
const RUN: &[&str] = &["run", "--purpose", "ask-claude", "x"];

#[test]
fn admissions_and_stops_allow_foreign_keys_held_by_concurrent_jobs() {
    let Some(server) = server() else { return };
    let url = server.new_database("project_guard");
    let fake = super::master::project();
    fake.write(
        SETTINGS,
        format!("project: locks\nurl: {url}?options=-clock_timeout%3D1000\n"),
    );
    fake.stdout_of(&["master", "start", "Test concurrent job writes"]);

    // A job or check insert holds this lock while it owns the master
    // or job row needed by the other command. Bound a regression's wait.
    let mut db = server.client("project_guard");
    let mut tx = db.transaction().unwrap();
    tx.query_one(
        "SELECT id FROM project WHERE id = 'locks' FOR KEY SHARE",
        &[],
    )
    .unwrap();
    fake.stdout_of(RUN);
    fake.stdout_of(&["master", "stop", "1"]);
    tx.commit().unwrap();
}

#[test]
fn projects_in_one_database_keep_their_identity_and_private_settings() {
    let Some(server) = server() else { return };
    let first = Fake::replaying("claude", "claude_tool.jsonl");
    first.git("init -q");
    let user = format!("tests:{PASSWORD}@");
    let url = server.shared_url().replace("tests@", &user);
    let args = ["init", "--database-url", &url];
    let init = || first.super_code(&args).output().unwrap();
    let output = init();
    let said = String::from_utf8_lossy(&output.stdout).into_owned() + &stderr_of(&output);
    assert!(said.contains("wrote ./.super-code/database.yaml"));
    assert!(said.contains("Database: postgres://tests@["));
    assert!(said.contains("/postgres, schema public: connected."));
    assert!(!said.contains(PASSWORD));
    let settings = fs::metadata(first.project_file(SETTINGS)).unwrap();
    assert_eq!(settings.permissions().mode() & 0o777, 0o600);
    first.git(&format!("check-ignore -q {SETTINGS}"));
    let original = first.read(SETTINGS);
    init();
    assert_eq!(first.read(SETTINGS), original);

    first.stdout_of(RUN);
    assert!(first.stdout_of(&["show", "1"]).contains(" run=1 "));
    assert!(!first.path("store/runs.db").exists());
    assert!(!first.project_file(".super-code/runs.db").exists());
    let second = Fake::replaying("claude", "claude_tool.jsonl");
    second.write(SETTINGS, format!("project: second\nurl: {url}\n"));
    second.stdout_of(RUN);
    second.stdout_of(RUN);
    assert!(second.stdout_of(&["show"]).contains(" run=2 "));
    let reason = "error: run 3 is not in the records of work in postgres://tests@";
    assert!(second.refused(&["show", "3"], 1).starts_with(reason));
    let record = second.record("1");
    assert_eq!(record["cwd"], second.work().display().to_string());
    first.rejects(&["show", "2"], "run 2 is not in");
}

#[test]
fn bad_settings_and_unreachable_sockets_never_fall_back_or_print_passwords() {
    let fake = Fake::without_vendor();
    let socket = fake.path("no-server").to_string_lossy().replace('/', "%2F");
    let ca = "sslmode=verify-ca&sslrootcert=no%20root";
    let client = "sslmode=verify-full&sslcert=no-cert&sslkey=no-key&connect_timeout=1";
    for (options, code, cause) in [
        ("", 3, "no server at that socket"),
        ("sslcert=one", 1, "sslcert and sslkey go together"),
        (ca, 3, "cannot read sslrootcert no root"),
        (client, 3, "cannot read no-cert"),
    ] {
        let url = format!("postgres://tests:{PASSWORD}@{socket}/postgres?{options}");
        let line = fake.refused(&["show", "--database-url", &url], code);
        assert_has(&line, &[cause]);
        if code == 3 {
            assert!(line.starts_with("super-code HALT: store-unreachable: cannot connect to the database at postgres://tests@"));
        }
        assert!(!line.contains(PASSWORD));
    }
    fake.write(SETTINGS, "project: test\nunknown_key: true\n");
    fake.rejects(&["show"], "not the settings super-code writes");
    assert!(!fake.path("store/runs.db").exists());
    assert!(!fake.project_file(".super-code/runs.db").exists());
}

#[test]
fn a_database_loss_kills_the_run_and_records_the_halt_on_reconnection() {
    let Some(server) = server() else { return };
    let url = server.new_database("lost_mid_run");
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.write(SETTINGS, format!("project: lost\nurl: {url}\n"));
    fake.set("hold", "");
    let mut command = fake.command(RUN);
    command.stdout(Stdio::null()).stderr(Stdio::piped());
    let run = command.spawn().unwrap();
    wait_until("vendor session recorded", || {
        fake.calls() == 1 && fake.record("1")["session_id"].is_string()
    });
    let session = fake.record("1")["session_id"].as_str().unwrap().to_owned();
    let watch = fake.stdout_of(&["watch", "--once"]);
    assert!(watch.contains("status=running"));
    let mut admin = server.client("postgres");
    let mut sql = |statement| admin.batch_execute(statement).unwrap();
    sql("ALTER DATABASE lost_mid_run ALLOW_CONNECTIONS false");
    sql("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = 'lost_mid_run'");
    let started = Instant::now();
    let output = run.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert!(stderr_of(&output).starts_with("super-code HALT: store-unreachable:"));
    assert!(started.elapsed().as_secs() < 30);

    // A different database can have the same project and run numbers.
    let alternate = server.new_database("other_after_loss");
    fake.write(SETTINGS, format!("project: lost\nurl: {alternate}\n"));
    assert_eq!(fake.stdout_of(&["halt", "show"]), "");
    fake.write(SETTINGS, format!("project: lost\nurl: {url}\n"));
    sql("ALTER DATABASE lost_mid_run ALLOW_CONNECTIONS true");
    // This schema shares the same endpoint and project name. It must
    // leave the original schema's loss note alone.
    let own = format!("{url}?options=-csearch_path%3Danother_schema");
    fake.write(SETTINGS, format!("project: lost\nurl: {own}\n"));
    assert_eq!(fake.stdout_of(&["halt", "show"]), "");
    fake.write(SETTINGS, format!("project: lost\nurl: {url}\n"));
    // A second outage while recording the halt must not consume the note.
    let mut db = server.client("lost_mid_run");
    db.batch_execute("ALTER TABLE halt RENAME TO unavailable_halt")
        .unwrap();
    fake.rejects(&["halt", "show"], "the server refused");
    db.batch_execute("ALTER TABLE unavailable_halt RENAME TO halt")
        .unwrap();
    let halt = fake.stdout_of(&["halt", "show"]);
    assert!(halt.starts_with("halt=store-lost "), "{halt}");
    recovery::assert_lost(&fake, &session);

    // A server that rejects a query is still reachable.
    let rename = "ALTER TABLE run RENAME TO unavailable";
    db.batch_execute(rename).unwrap();
    fake.rejects(&["show"], "the server refused");
    assert_eq!(fake.stdout_of(&["halt", "show"]), halt);
}

/// Reject the second half of finishing a run, then retry exactly the same
/// write twice. Only one completed run and one result should survive.
#[test]
fn a_terminal_event_and_its_run_commit_together_and_survive_a_lost_reply() {
    use std::time::Duration;

    use super_code::error::Error;
    use super_code::store::{Store, place};
    use super_code::vendors::event::{Outcome, Status, Stream};

    for url in [None, server().map(|db| db.new_database("finish_run"))] {
        let fake = Fake::replaying("claude", "claude_tool.jsonl");
        if let Some(url) = &url {
            fake.write(SETTINGS, format!("project: finish\nurl: {url}\n"));
        }
        let open = || {
            let folder = fake.project_file(".super-code");
            Store::open(place::locate(&folder, None, Some(&fake.path("store"))).unwrap()).unwrap()
        };
        let store = open();
        if url.is_some() {
            let mut db = server().unwrap().client("finish_run");
            db.batch_execute(
                "CREATE FUNCTION interrupt() RETURNS trigger LANGUAGE plpgsql AS
                 $$ BEGIN RAISE EXCEPTION 'write interrupted'; END $$;
                 CREATE TRIGGER refuse BEFORE INSERT ON event FOR EACH ROW
                 WHEN (NEW.body->>'type' = 'result') EXECUTE FUNCTION interrupt()",
            )
            .unwrap();
            fake.rejects(RUN, "write interrupted");
            db.batch_execute("DROP TRIGGER refuse ON event").unwrap();
        } else {
            let db = rusqlite::Connection::open(fake.path("store/runs.db")).unwrap();
            db.execute_batch(
                "CREATE TRIGGER refuse BEFORE INSERT ON event
                 WHEN json_extract(NEW.body, '$.type') = 'result'
                 BEGIN SELECT RAISE(ABORT, 'write interrupted'); END;",
            )
            .unwrap();
            fake.rejects(RUN, "write interrupted");
            db.execute_batch("DROP TRIGGER refuse").unwrap();
        }
        let run = store.run(Some(1)).unwrap();
        assert_eq!(run.status, "running");
        assert!(run.ended_at.is_none());
        let before = store.events_after(1, 0).unwrap().len();
        let lines = store.raw_lines(1).unwrap().len();
        let outcome = Outcome {
            final_message: Some("done".to_owned()),
            session_id: run.session_id,
            ..Outcome::default()
        };
        // Two consecutive equal lines are real events, unlike a replay of
        // a single operation after a lost database reply.
        for _ in 0..2 {
            store.add_raw_line(1, Stream::Stderr, "progress").unwrap();
            store
                .add_event(1, r#"{"type":"text","text":"progress"}"#)
                .unwrap();
        }
        for _ in 0..2 {
            store
                .finish_run(
                    1,
                    Status::Completed,
                    Some(0),
                    Duration::from_secs(1),
                    &outcome,
                )
                .unwrap();
        }
        store.note_lost_run(
            1,
            &Error::StoreUnreachable {
                endpoint: store.shown().to_owned(),
                cause: "final acknowledgement lost".to_owned(),
            },
        );
        let reopened = open();
        assert!(reopened.open_halt().unwrap().is_none());
        let run = reopened.run(Some(1)).unwrap();
        assert_eq!(run.status, "completed");
        assert!(run.ended_at.is_some());
        assert_eq!(reopened.raw_lines(1).unwrap().len(), lines + 2);
        let events = reopened.events_after(1, 0).unwrap();
        assert_eq!(events.len(), before + 3);
        assert_eq!(events[before].1, events[before + 1].1);
        let result: serde_json::Value = serde_json::from_str(&events[before + 2].1).unwrap();
        assert_eq!(result["type"], "result");
        assert_eq!(result["status"], run.status);
        assert_eq!(result["final_message"], run.final_message.unwrap());
    }
}

/// Simulate an unrelated process receiving both stored PIDs on the next
/// boot. No signal should be sent to the copy of the test harness we use.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_new_boot_releases_a_job_even_when_the_process_numbers_are_reused() {
    for url in [None, server().map(|db| db.new_database("after_reboot"))] {
        let fake = Fake::replaying("claude", "claude_tool.jsonl");
        if let Some(url) = &url {
            fake.write(SETTINGS, format!("project: test\nurl: {url}\n"));
        }
        for _ in 0..3 {
            fake.stdout_of(RUN);
        }
        let pid = std::process::id();
        let simulate = format!(
            "UPDATE run SET status='running', ended_at=NULL, recorder_pid={pid}, vendor_pid={pid};
             UPDATE run SET boot_id=boot_id || '-old' WHERE id=1;
             UPDATE run SET boot_id=NULL WHERE id=3;"
        );
        if url.is_some() {
            let mut pg = server().unwrap().client("after_reboot");
            pg.batch_execute(&simulate).unwrap();
        } else {
            rusqlite::Connection::open(fake.path("store/runs.db"))
                .unwrap()
                .execute_batch(&simulate)
                .unwrap();
        }
        let abandoned = fake.record("1");
        assert_eq!(abandoned["status"], "killed");
        assert_eq!(abandoned["interruption"], "abandoned");
        assert!(abandoned["ended_at"].is_null());
        assert!(abandoned["duration_ms"].is_number());
        assert_eq!(abandoned["elapsed_ms"], fake.record("1")["elapsed_ms"]);
        // Both a current boot and a legacy store require the process checks.
        assert_eq!(fake.record("2")["status"], "running");
        assert_eq!(fake.record("3")["status"], "running");
    }
}
