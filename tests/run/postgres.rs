//! Provides the scenario of a person's database: init with a URL, runs recorded
//! there, two projects in one database, and a database that is down at the start
//! or goes away mid-run, to support a store on any Postgres so that each of these
//! is said plainly and nothing goes on unrecorded.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use crate::database::server;
use crate::support::{Fake, stderr_of, test_git};

/// A password the test server never asks for, so that a test can see it is
/// never shown.
const PASSWORD: &str = "pw-never-shown";

fn with_password(url: &str) -> String {
    url.replacen(
        "postgres://tests@",
        &format!("postgres://tests:{PASSWORD}@"),
        1,
    )
}

#[test]
fn a_project_records_into_the_database_init_keeps_and_never_sees_another_projects_runs() {
    let first = Fake::replaying("claude", "claude_tool.jsonl");
    test_git()
        .args(["init", "-q"])
        .current_dir(first.work())
        .status()
        .expect("git init");
    let url = with_password(&server().shared_url());

    // Init keeps the URL, connects and says so, and shows no password.
    let init = first
        .super_code(&["init", "--database-url", &url])
        .env_remove("SUPER_CODE_DATABASE_URL")
        .output()
        .expect("init runs");
    // The test's configs name no orchestration purposes, so init ends with
    // that fault; the database is set up all the same.
    let said = String::from_utf8_lossy(&init.stdout).into_owned() + &stderr_of(&init);
    assert!(said.contains("wrote ./.super-code/database.yaml"), "{said}");
    assert!(
        said.contains("Database: postgres://tests@[")
            && said.contains("/postgres, schema public: connected."),
        "{said}"
    );
    assert!(!said.contains(PASSWORD), "{said}");
    let settings = first.project_file(".super-code/database.yaml");
    let mode = fs::metadata(&settings)
        .expect("the settings")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    let ignored = test_git()
        .args(["check-ignore", "-q", ".super-code/database.yaml"])
        .current_dir(first.work())
        .status()
        .expect("git check-ignore");
    assert!(ignored.success(), "Git must never pick up the URL");

    // Later commands find the database by the project's own file.
    let run = ["run", "--purpose", "ask-claude", "x"];
    first
        .super_code(&run)
        .env_remove("SUPER_CODE_DATABASE_URL")
        .assert()
        .success();
    let shown = first
        .super_code(&["show", "1"])
        .env_remove("SUPER_CODE_DATABASE_URL")
        .output()
        .expect("show");
    assert!(String::from_utf8_lossy(&shown.stdout).contains(" run=1 "));

    // A second project in the same database numbers its own runs and sees only them.
    let second = Fake::replaying("claude", "claude_tool.jsonl");
    second.stdout_of(&run);
    second.stdout_of(&run);
    let newest = second.stdout_of(&["show"]);
    assert!(newest.contains(" run=2 "), "{newest}");
    let missing = second.super_code(&["show", "3"]).assert().failure();
    let missing = stderr_of(missing.get_output());
    assert!(
        missing.starts_with("error: run 3 is not in project work at postgres://tests@"),
        "{missing}"
    );
    let record = second.stdout_of(&["show", "1", "--json"]);
    assert!(
        record.contains(&second.work().display().to_string()),
        "{record}"
    );
    assert!(
        !record.contains(&first.work().display().to_string()),
        "{record}"
    );

    // A database that cannot be reached is a halt, with the cause and no password.
    let nowhere = first.path("no-server");
    fs::create_dir(&nowhere).expect("a folder with no server");
    let dead = with_password(&format!(
        "postgres://tests@{}/postgres",
        nowhere.display().to_string().replace('/', "%2F")
    ));
    let refused = first
        .super_code(&["show", "--database-url", &dead])
        .output()
        .expect("show");
    let line = stderr_of(&refused);
    assert_eq!(refused.status.code(), Some(3), "{line}");
    assert!(
        line.starts_with("super-code HALT: store-unreachable: cannot connect to the database at postgres://tests@"),
        "{line}"
    );
    assert!(line.contains("no server at that socket"), "{line}");
    assert!(!line.contains(PASSWORD), "{line}");
}

#[test]
fn a_run_that_loses_its_database_stops_its_agent_and_the_loss_is_recorded_when_it_is_back() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    let url = server().new_database("lost_mid_run");
    fake.set("hold", "");
    let mut run = std::process::Command::new(assert_cmd::cargo::cargo_bin("super-code"))
        .args(["run", "--purpose", "ask-claude", "x"])
        .current_dir(fake.work())
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", fake.path("bin").display()),
        )
        .env("FAKE_STATE", fake.path("state"))
        .env("SUPER_CODE_DATABASE_URL", &url)
        .env_remove("SUPER_CODE_PROJECT")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("start super-code");
    wait_until(|| stdout_in(&fake, &url, &["watch", "--once"]).contains("status=running"));

    // The database refuses every connection, and the run's is cut.
    let mut admin = server().client("postgres");
    admin
        .batch_execute(
            "ALTER DATABASE lost_mid_run ALLOW_CONNECTIONS false; \
             SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = 'lost_mid_run'",
        )
        .expect("cut the database off");
    let started = Instant::now();
    let status = run.wait().expect("the run ends");
    let mut stderr = String::new();
    std::io::Read::read_to_string(&mut run.stderr.take().expect("stderr"), &mut stderr)
        .expect("read stderr");
    assert_eq!(status.code(), Some(3), "{stderr}");
    assert!(
        stderr.starts_with("super-code HALT: store-unreachable:"),
        "{stderr}"
    );
    assert!(started.elapsed() < Duration::from_secs(30));

    // Back: the first command records why the run ended, and halts the work.
    admin
        .batch_execute("ALTER DATABASE lost_mid_run ALLOW_CONNECTIONS true")
        .expect("let connections in");
    let halts = stdout_in(&fake, &url, &["halt", "show"]);
    assert!(halts.starts_with("halt=store-lost "), "{halts}");
    let record = stdout_in(&fake, &url, &["show", "1", "--json"]);
    let record: serde_json::Value = serde_json::from_str(&record).expect("json");
    assert_eq!(record["status"], "killed");
    let events = stdout_in(&fake, &url, &["show", "1", "--events"]);
    assert!(
        events
            .lines()
            .last()
            .is_some_and(|line| line.contains("could not be reached")),
        "{events}"
    );
}

/// The stdout of a command that succeeds, on the database at `url`.
fn stdout_in(fake: &Fake, url: &str, args: &[&str]) -> String {
    let assert = fake
        .super_code(args)
        .env("SUPER_CODE_DATABASE_URL", url)
        .assert()
        .success();
    String::from_utf8_lossy(&assert.get_output().stdout).into_owned()
}

fn wait_until(done: impl Fn() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "never happened"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn the_tables_are_made_once_by_many_processes_at_once_and_a_newer_store_is_refused() {
    let fake = Fake::without_vendor();
    let url = server().new_database("made_at_once");

    // Eight commands meet an empty database at once; each finds the tables whole.
    let started: Vec<std::process::Child> = (0..8)
        .map(|_| {
            std::process::Command::new(assert_cmd::cargo::cargo_bin("super-code"))
                .args(["halt", "show"])
                .current_dir(fake.work())
                .env("SUPER_CODE_DATABASE_URL", &url)
                .env_remove("SUPER_CODE_PROJECT")
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("start super-code")
        })
        .collect();
    for child in started {
        let output = child.wait_with_output().expect("it ends");
        assert!(output.status.success(), "{}", stderr_of(&output));
    }
    let mut client = server().client("made_at_once");
    let versions: Vec<i32> = client
        .query(
            "SELECT version FROM super_code_migration ORDER BY version",
            &[],
        )
        .expect("the versions")
        .iter()
        .map(|row| row.get(0))
        .collect();
    assert_eq!(versions, [1]);
    // And they all took the one identity the first of them made for the project.
    let projects: i64 = client
        .query_one("SELECT count(*) FROM project", &[])
        .expect("the projects")
        .get(0);
    assert_eq!(projects, 1);

    // Every table of records is keyed by its project.
    let unkeyed: Vec<String> = client
        .query(
            "SELECT table_name::text FROM information_schema.tables t WHERE table_schema = 'public' \
             AND table_name NOT IN ('project', 'super_code_migration') AND NOT EXISTS \
             (SELECT 1 FROM information_schema.columns c WHERE c.table_schema = t.table_schema \
             AND c.table_name = t.table_name AND c.column_name = 'project' AND c.is_nullable = 'NO')",
            &[],
        )
        .expect("the tables")
        .iter()
        .map(|row| row.get(0))
        .collect();
    assert!(unkeyed.is_empty(), "{unkeyed:?}");

    // A schema the URL names is made, and the tables go there.
    let own = format!("{url}?options=-csearch_path%3Dits_own");
    stdout_in(&fake, &own, &["halt", "show"]);
    let made: i64 = client
        .query_one(
            "SELECT count(*) FROM information_schema.tables WHERE table_schema = 'its_own'",
            &[],
        )
        .expect("the schema")
        .get(0);
    assert!(made > 5, "{made}");

    // A store a newer super-code changed is left alone, with the reason.
    client
        .batch_execute("INSERT INTO super_code_migration (version) VALUES (99)")
        .expect("a newer version");
    let refused = fake
        .super_code(&["halt", "show"])
        .env("SUPER_CODE_DATABASE_URL", &url)
        .output()
        .expect("halt show");
    let line = stderr_of(&refused);
    assert!(!refused.status.success());
    assert!(line.contains("newer than this super-code knows"), "{line}");
}
