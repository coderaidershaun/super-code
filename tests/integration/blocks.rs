//! Provides failed and retried escalation scenarios, to support recovery so that
//! a retry leaves no phantom evidence and claims at most one step-up.

use std::sync::Barrier;
use std::thread;

use super_code::store::{NewRun, Store, place};

use crate::support::database::{record_new_fakes_in, server};
use crate::support::job::{VALIDATION, edit_table, written};
use crate::support::{Fake, rejected, stdout, wait_until};

fn open_store(fake: &Fake) -> Store {
    let folder = fake.project_file(".super-code");
    Store::open(place::locate(&folder, None, Some(&fake.path("store"))).unwrap()).unwrap()
}

fn block(fake: &Fake) -> assert_cmd::Command {
    fake.in_packet("o1", &["check", "block", "M1", "--reason", "grep is gone"])
}

fn packet_only_job(url: Option<&str>) -> Fake {
    record_new_fakes_in(url);
    let fake = written(VALIDATION);
    record_new_fakes_in(None);
    edit_table(&fake, &[("on_block: request", "on_block: packet")]);
    fake.packets("ready");
    fake
}

#[test]
fn a_block_after_admission_refuses_the_worker_without_barring_its_peer() {
    for url in [
        None,
        server().map(|db| db.new_database("blocked_admission")),
    ] {
        let fake = packet_only_job(url.as_deref());
        let store = open_store(&fake);
        let root = fake.work().display().to_string();
        // Model a worker that has passed its command's checks and is about
        // to register. The block wins the database lock first.
        let worker = NewRun {
            purpose: "ask-claude",
            label: None,
            config: "default",
            config_file: "config-default.yaml",
            overridden: None,
            skills: &[],
            skills_version: None,
            vendor: "claude",
            model: "haiku",
            effort: "low",
            inexact: None,
            prompt: "Work",
            cwd: &root,
            command: &[],
            session: None,
            resumed_from: None,
            parent: None,
            step: None,
            skills_from: "config",
            role: None,
            why: None,
            job: Some("1"),
            packet: Some("o1"),
        };
        let before = store.sessions("1").unwrap().len();
        stdout(block(&fake));
        let error = store.start_run(&worker).unwrap_err().to_string();
        assert!(error.contains("a must of its packet is blocked"), "{error}");
        assert_eq!(store.sessions("1").unwrap().len(), before);
        store
            .start_run(&NewRun {
                packet: Some("o2"),
                ..worker
            })
            .unwrap();
    }
}

#[test]
fn a_block_after_registration_prevents_releasing_the_vendor() {
    let fake = packet_only_job(None);
    let db = rusqlite::Connection::open(fake.path("store/runs.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER block_at_release AFTER UPDATE OF vendor_pid ON run
         WHEN NEW.packet = 'o1' BEGIN
           UPDATE packet SET status = 'blocked' WHERE job = NEW.job AND id = NEW.packet;
           INSERT INTO check_record (job, packet, check_id, result, evidence, source, phase, at)
           VALUES (NEW.job, NEW.packet, 'M1', 'blocked', 'busy', 'agent', 'work',
                   strftime('%Y-%m-%dT%H:%M:%fZ', 'now'));
         END;",
    )
    .unwrap();
    let calls = fake.calls();
    let args = [
        "run",
        "--purpose",
        "ask-claude",
        "--fit-prompt",
        "none",
        "work",
    ];
    let output = fake.in_packet("o1", &args).output().unwrap();
    let events = String::from_utf8(output.stdout).unwrap();
    assert!(
        events.contains("a must of its packet is blocked"),
        "{events}"
    );
    assert!(!output.status.success());
    assert_eq!(fake.calls(), calls);
}

fn interrupt_first_commit(pg: &mut postgres::Client) {
    // The deferred trigger fires after INSERT RETURNING handed back an id.
    // Its sequence survives rollback. Only the second COMMIT may succeed.
    pg.batch_execute(
        "CREATE SEQUENCE attempts;
         CREATE FUNCTION disconnect_once() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
           IF nextval('attempts') = 1 THEN
             PERFORM pg_advisory_xact_lock(71);
             RAISE EXCEPTION 'connection lost' USING ERRCODE = '08006';
           END IF;
           RETURN NEW;
         END $$;
         CREATE CONSTRAINT TRIGGER disconnect_on_commit AFTER INSERT ON check_record
         DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION disconnect_once()",
    )
    .unwrap();
}

#[test]
fn an_uncommitted_check_is_repeated_after_reconnecting() {
    let Some(db) = server() else { return };
    let name = "check_commit_rollback";
    let fake = packet_only_job(Some(&db.new_database(name)));
    let mut pg = db.client(name);
    interrupt_first_commit(&mut pg);
    // The first transaction obtains an id but fails at COMMIT. Report
    // the replacement id so the next round counts the surviving result.
    fake.write("out.txt", "a different word\n");
    stdout(fake.in_packet("o1", &["check", "run"]));
    let store = open_store(&fake);
    let records = store.checks("1", "o1").unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].result, "fail");
    assert_eq!(records[0].counted, 1);
    let attempts: i64 = pg
        .query_one("SELECT last_value FROM attempts", &[])
        .unwrap()
        .get(0);
    assert_eq!(attempts, 2);
}

#[test]
fn a_disconnected_commit_retries_a_block_whose_receipt_rolled_back() {
    let Some(db) = server() else { return };
    let name = "block_commit_rollback";
    let fake = packet_only_job(Some(&db.new_database(name)));
    let mut pg = db.client(name);
    interrupt_first_commit(&mut pg);
    assert!(stdout(block(&fake)).contains("Only this packet stops"));
    let attempts: i64 = pg
        .query_one("SELECT last_value FROM attempts", &[])
        .unwrap()
        .get(0);
    assert_eq!(attempts, 2);
    let store = open_store(&fake);
    assert_eq!(store.checks("1", "o1").unwrap().len(), 1);
    assert_eq!(store.packets("1").unwrap()[0].status, "blocked");
}

#[test]
fn an_identical_competing_block_is_not_the_interrupted_callers_receipt() {
    let Some(db) = server() else { return };
    let name = "block_competing";
    let fake = packet_only_job(Some(&db.new_database(name)));
    let mut pg = db.client(name);
    interrupt_first_commit(&mut pg);
    // Hold the first COMMIT at its deferred trigger. Queue a second blocker
    // on the job row before allowing the first transaction to roll back.
    thread::scope(|scope| {
        let mut gate = pg.transaction().unwrap();
        gate.batch_execute("SELECT pg_advisory_xact_lock(71)")
            .unwrap();
        let mut monitor = db.client(name);
        let waiting = "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database()
                       AND cardinality(pg_blocking_pids(pid)) > 0";
        let mut wait = |count: i64| {
            wait_until("blockers queued", || {
                monitor.query_one(waiting, &[]).unwrap().get::<_, i64>(0) == count
            });
        };
        let first = scope.spawn(|| rejected(block(&fake), "changed during this operation"));
        wait(1);
        let second = scope.spawn(|| stdout(block(&fake)));
        wait(2);
        gate.commit().unwrap();
        assert!(second.join().unwrap().contains("Only this packet stops"));
        first.join().unwrap();
    });
    assert_eq!(open_store(&fake).checks("1", "o1").unwrap().len(), 1);
}

/// Fail either the packet transition or the insert, then remove the fault
/// so the same orchestrator can retry its judgement.
fn interrupt(fake: &Fake, store: &Store, mut db: Option<&mut postgres::Client>, packet_only: bool) {
    let status = if packet_only { "blocked" } else { "stopped" };
    for (event, table, condition) in [
        (
            "UPDATE OF status",
            "packet",
            format!("NEW.status = '{status}'"),
        ),
        (
            "INSERT",
            "check_record",
            "NEW.result = 'blocked'".to_owned(),
        ),
    ] {
        let trigger = format!("CREATE TRIGGER refuse BEFORE {event} ON {table}");
        if let Some(pg) = &mut db {
            pg.batch_execute(&format!(
                "CREATE OR REPLACE FUNCTION interrupt() RETURNS trigger LANGUAGE plpgsql AS
                 $$ BEGIN RAISE EXCEPTION 'write interrupted'; END $$;
                 {trigger} FOR EACH ROW WHEN ({condition}) EXECUTE FUNCTION interrupt()"
            ))
            .unwrap();
            rejected(block(fake), "write interrupted");
            pg.batch_execute(&format!("DROP TRIGGER refuse ON {table}"))
                .unwrap();
        } else {
            let sql = rusqlite::Connection::open(fake.path("store/runs.db")).unwrap();
            sql.execute_batch(&format!(
                "{trigger} WHEN {condition} BEGIN SELECT RAISE(ABORT, 'write interrupted'); END;"
            ))
            .unwrap();
            rejected(block(fake), "write interrupted");
            sql.execute_batch("DROP TRIGGER refuse").unwrap();
        }
        let job = store.job("1").unwrap().unwrap();
        assert_eq!(job.status, "confirmed");
        assert!(job.stop_reason.is_none());
        assert!(
            store
                .packets("1")
                .unwrap()
                .iter()
                .all(|p| p.status == "confirmed")
        );
        assert!(store.checks("1", "o1").unwrap().is_empty());
    }
}

#[test]
fn a_retry_records_exactly_one_block_and_stops_only_the_requested_packets() {
    for (name, packet_only) in [("block_job", false), ("block_packet", true)] {
        for url in [None, server().map(|db| db.new_database(name))] {
            record_new_fakes_in(url.as_deref());
            let fake = written(VALIDATION);
            record_new_fakes_in(None);
            if packet_only {
                edit_table(&fake, &[("on_block: request", "on_block: packet")]);
            }
            fake.packets("ready");
            let mut pg = url.map(|_| server().unwrap().client(name));
            let store = open_store(&fake);
            interrupt(&fake, &store, pg.as_mut(), packet_only);

            let said = stdout(block(&fake));
            let checks = store.checks("1", "o1").unwrap();
            assert_eq!(checks.len(), 1);
            assert_eq!(checks[0].check_id, "M1");
            assert_eq!(checks[0].result, "blocked");
            assert_eq!(
                checks[0].evidence,
                "blocked by the orchestrator: grep is gone"
            );
            let job = store.job("1").unwrap().unwrap();
            let packets = store.packets("1").unwrap();
            assert_eq!(packets[0].status, "blocked");
            if packet_only {
                assert!(said.contains("Only this packet stops"));
                assert_eq!(job.status, "confirmed");
                assert!(job.stop_reason.is_none());
                assert_eq!(packets[1].status, "confirmed");
            } else {
                assert!(said.contains("The request stops"));
                assert_eq!(job.status, "stopped");
                assert!(job.stop_reason.unwrap().contains("grep is gone"));
                assert_eq!(packets[1].status, "stopped");
            }
        }
    }
}

#[test]
fn repeated_and_competing_runs_claim_only_one_pending_step_up_each() {
    for url in [None, server().map(|db| db.new_database("step_up_claim"))] {
        record_new_fakes_in(url.as_deref());
        let fake = written(VALIDATION);
        record_new_fakes_in(None);
        let store = open_store(&fake);
        for rung in [2, 3] {
            store.add_step_up("1", "o1", rung, "M1", rung).unwrap();
        }
        let race = |left, right| {
            let other = open_store(&fake);
            let gate = &Barrier::new(2);
            thread::scope(|scope| {
                let first = scope.spawn(move || {
                    gate.wait();
                    other.take_step_up("1", "o1", left).unwrap()
                });
                gate.wait();
                let second = store.take_step_up("1", "o1", right).unwrap();
                let first = first.join().unwrap();
                assert_ne!(first, second);
                if first { left } else { right }
            })
        };
        race(7, 7);
        assert!(!store.take_step_up("1", "o1", 7).unwrap());
        let steps = store.step_ups("1", "o1").unwrap();
        assert_eq!(steps[0].taken_by, Some(7));
        assert_eq!(steps[1].taken_by, None);
        let winner = race(8, 9);
        let steps = store.step_ups("1", "o1").unwrap();
        assert_eq!(steps[0].taken_by, Some(7));
        assert_eq!(steps[1].taken_by, Some(winner));
    }
}
