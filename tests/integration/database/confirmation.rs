//! Provides interrupted confirmation trials, to support retries after a failed write
//! so that a job and all its packets become eligible for work together.

use super_code::store::{Store, place};

use crate::support::{Fake, database, job, rejected};

fn reject_write(fake: &Fake, database: Option<&str>, table: &str) {
    let (column, condition) = match table {
        "job" => ("confirmed_hash", ""),
        "packet" => ("validation_hash", "WHEN (NEW.id = 'o2')"),
        _ => unreachable!(),
    };
    if let Some(name) = database {
        database::server()
            .unwrap()
            .client(name)
            .batch_execute(&format!(
                "CREATE FUNCTION interrupt() RETURNS trigger LANGUAGE plpgsql AS
             $$ BEGIN RAISE EXCEPTION 'confirmation interrupted'; END $$;
             CREATE TRIGGER refuse BEFORE UPDATE OF {column} ON {table}
             FOR EACH ROW {condition} EXECUTE FUNCTION interrupt()"
            ))
            .unwrap();
    } else {
        rusqlite::Connection::open(fake.path("store/runs.db"))
            .unwrap()
            .execute_batch(&format!(
                "CREATE TRIGGER refuse BEFORE UPDATE OF {column} ON {table} {condition}
                 BEGIN SELECT RAISE(ABORT, 'confirmation interrupted'); END;"
            ))
            .unwrap();
    }
}

fn restore_writes(fake: &Fake, database: Option<&str>, table: &str) {
    if let Some(name) = database {
        database::server()
            .unwrap()
            .client(name)
            .batch_execute(&format!("DROP TRIGGER refuse ON {table}"))
            .unwrap();
    } else {
        rusqlite::Connection::open(fake.path("store/runs.db"))
            .unwrap()
            .execute_batch("DROP TRIGGER refuse")
            .unwrap();
    }
}

fn assert_closed(fake: &Fake, store: &Store) {
    let job = store.job("1").unwrap().unwrap();
    assert_eq!(job.status, "written");
    assert!(job.confirmed_hash.is_none());
    assert!(job.said.is_none());
    let packets = store.packets("1").unwrap();
    assert_eq!(packets.len(), 2);
    for packet in packets {
        assert_eq!(packet.status, "written", "{}", packet.id);
        assert!(packet.validation_hash.is_none());
        assert!(packet.fit.is_some());
    }
    rejected(fake.in_packet("o1", &["check", "run"]), "is not ready");
    rejected(
        fake.in_packet("o1", &["run", "--tier", "standard", "Write"]),
        "is written",
    );
    fake.rejects(&["packets", "start", "1"], "it is not");
}

fn legacy_confirmation(fake: &Fake, store: &Store) {
    // Older releases wrote packet approvals before the job receipt.
    let hash = super_code::packets::file_hash(&fake.job_file("o1/validation.yaml"));
    store.confirm_packet("1", "o1", &hash).unwrap();
    for args in [
        &["check", "run"][..],
        &["run", "--tier", "standard", "Write"],
    ] {
        rejected(fake.in_packet("o1", args), "confirmation is incomplete");
    }
}

#[test]
fn a_failed_confirmation_never_exposes_an_approved_subset() {
    for (name, table) in [("auto_approval", "job"), ("manual_approval", "packet")] {
        for pg in std::iter::once(None).chain(database::server().map(Some)) {
            let url = pg.map(|server| server.new_database(name));
            database::record_new_fakes_in(url.as_deref());
            let fake = job::written(job::VALIDATION);
            database::record_new_fakes_in(None);
            let folder = fake.project_file(".super-code");
            let store =
                Store::open(place::locate(&folder, None, Some(&fake.path("store"))).unwrap())
                    .unwrap();
            let hash;
            let command: &[&str] = if table == "packet" {
                job::edit_table(&fake, &[("confirm: none", "confirm: person")]);
                hash = job::hash_of(&fake.packets("ready"));
                &[
                    "packets", "confirm", "1", "--hash", &hash, "--said", "Build it",
                ]
            } else {
                &["packets", "ready", "1"]
            };

            reject_write(&fake, pg.map(|_| name), table);
            fake.rejects(command, "confirmation interrupted");
            assert_closed(&fake, &store);
            let calls = fake.calls();
            restore_writes(&fake, pg.map(|_| name), table);
            legacy_confirmation(&fake, &store);
            fake.stdout_of(command);
            let job = store.job("1").unwrap().unwrap();
            assert_eq!(job.status, "confirmed");
            assert!(job.confirmed_hash.is_some());
            assert!(job.said.is_some());
            for packet in store.packets("1").unwrap() {
                assert_eq!(packet.status, "confirmed");
                assert!(packet.validation_hash.is_some());
            }
            assert_eq!(fake.calls(), calls);
        }
    }
}
