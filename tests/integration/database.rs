//! Provides tests of Postgres isolation and failures, to support private project
//! records so that a lost database stops the run without exposing credentials.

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
    wait_until("vendor started", || fake.calls() == 1);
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
    // A second outage while recording the halt must not consume the note.
    let mut db = server.client("lost_mid_run");
    db.batch_execute("ALTER TABLE halt RENAME TO unavailable_halt")
        .unwrap();
    fake.rejects(&["halt", "show"], "the server refused");
    db.batch_execute("ALTER TABLE unavailable_halt RENAME TO halt")
        .unwrap();
    let halt = fake.stdout_of(&["halt", "show"]);
    assert!(halt.starts_with("halt=store-lost "), "{halt}");
    assert_eq!(fake.record("1")["status"], "killed");
    let events = fake.stdout_of(&["show", "1", "--events"]);
    let last = events.lines().last().unwrap();
    assert!(last.contains("could not be reached"), "{last}");
    assert_eq!(events.matches("could not be reached").count(), 1);

    // A server that rejects a query is still reachable.
    let rename = "ALTER TABLE run RENAME TO unavailable";
    db.batch_execute(rename).unwrap();
    fake.rejects(&["show"], "the server refused");
    assert_eq!(fake.stdout_of(&["halt", "show"]), halt);
}
