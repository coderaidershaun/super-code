//! Provides a two-store replay and concurrent PostgreSQL startup checks,
//! to support backend parity so that migrations preserve each project's records.

use crate::support::database::{record_new_fakes_in, server};
use crate::support::job::{VALIDATION, act, as_orchestrator, git, project, started, with_remote};
use crate::support::{Fake, assert_has, stderr_of};
use postgres::{Client, types::FromSqlOwned};
use serde_json::Value;

#[track_caller]
fn column<T: FromSqlOwned>(client: &mut Client, sql: &str) -> Vec<T> {
    let rows = client
        .query(sql, &[])
        .unwrap_or_else(|error| panic!("{sql}: {error:?}"));
    rows.iter().map(|row| row.get(0)).collect()
}

#[test]
fn sqlite_and_postgres_return_the_same_records_and_support_the_readme_queries() {
    let Some(server) = server() else { return };
    let url = server.new_database("same_records");
    let file = replay(None);
    let database = replay(Some(&url));
    assert_eq!(file.lines().count(), database.lines().count());
    for (index, (left, right)) in file.lines().zip(database.lines()).enumerate() {
        assert_eq!(left, right, "store history, line {}", index + 1);
    }
    let summary = ["round 1", "Pattern freehand", "rung 2 of the ladder"];
    assert_has(&file, &summary);
    assert_has(&file, &["o1 2 M1 2 -", "o1 freehand 4 [] 2 0 1 0 1 0 0 "]);
    let mut client = server.client("same_records");
    for (table, count) in [("runs", 4), ("packet", 2), ("check_record", 8)] {
        let sql = format!("SELECT count(*) FROM {table}");
        assert_eq!(column::<i64>(&mut client, &sql), [count], "{table}");
    }
    let readme = include_str!("../../README.md");
    let start = readme.find("-- which pattern, by which step").unwrap();
    let (block, _) = readme[start..].split_once("```").unwrap();
    let queries = block.split(';').filter(|sql| !sql.trim().is_empty());
    let answers = queries.map(|sql| client.query(sql, &[]).unwrap().len());
    assert_eq!(answers.collect::<Vec<_>>(), [2, 1, 2]);
}

/// Two failed rounds, a step-up, merge, cleanup, then every view of the stored job.
fn replay(url: Option<&str>) -> String {
    record_new_fakes_in(url);
    let (fake, packets) = started(VALIDATION, &[]);
    record_new_fakes_in(None);
    let (run, tree) = &packets[0];
    let orchestrate = |args: &[&str]| as_orchestrator(&fake, "o1", *run, args).output().unwrap();
    let pattern = [
        "check", "pattern", "freehand", "--step", "4", "--reason", "one file",
    ];
    assert!(orchestrate(&pattern).status.success());
    let mut report = String::new();
    for attempt in ["not yet\n", "nearly\n"] {
        std::fs::write(tree.join("out.txt"), attempt).unwrap();
        let output = orchestrate(&["check", "run"]);
        report.push_str(&String::from_utf8(output.stdout).unwrap());
    }
    fake.merge_work(&packets, "out.txt", "hello\n");
    let orchestrator = r#"
    super-code clean plan "prune, tests; freehand; prune by one tier-small agent" --concerns prune,tests
    super-code run --tier small --role reader --why "find what to prune" "Read." > /dev/null
    echo more >> out.txt
    super-code clean keep --concern prune --message "Say more." > /dev/null
    super-code clean outcome prune done
    super-code clean outcome tests nothing"#;
    act(&fake, orchestrator, "");
    with_remote(&fake);
    report += &fake.packets("verify");
    let newest: Value = serde_json::from_str(&fake.stdout_of(&["show", "--json"])).unwrap();
    report += &fake.packets("show");
    for run in 1..=newest["run"].as_i64().unwrap() {
        for flag in ["--json", "--events", "--raw"] {
            report += &fake.stdout_of(&["show", &run.to_string(), flag]);
        }
    }
    fake.refused(&["halt", "raise", "test-halt", "a halt to read back"], 3);
    report += &fake.stdout_of(&["halt", "show"]);
    let folder = fake.path("");
    let real = folder.canonicalize().unwrap();
    let report = without_commits(&report)
        .replace(&real.display().to_string(), "<fake>/")
        .replace(&folder.display().to_string(), "<fake>/");
    let normalized = report.lines().map(without_times).collect::<Vec<_>>();
    // Compare stored facts byte for byte, including policy and table hashes.
    format!("{}\n{}", normalized.join("\n"), outcomes(&fake, url))
}

/// Compare fields that the CLI does not expose. Both databases understand the
/// same SQL when booleans are cast to integers and nulls are kept as dashes.
fn outcomes(fake: &Fake, url: Option<&str>) -> String {
    let packet = "packet pattern step adds rounds first_pass step_ups step_ups_taken \
        orchestrators agents resumes cost_known policy_hash table_hash";
    let facts = [
        ("packet_outcome", "packet", packet),
        ("check_record", "id", "packet check_id after_run"),
        ("clean_step", "position", "step added removed"),
        ("step_up", "id", "packet round check_id rung taken_by"),
    ];
    let field = |name: &str| match name {
        "first_pass" | "cost_known" => format!("CAST({name} AS INTEGER)"),
        _ => format!("coalesce(CAST({name} AS TEXT), '-')"),
    };
    let mut database = url.map(|url| Client::connect(url, postgres::NoTls).unwrap());
    let mut lines = Vec::new();
    for (table, order, names) in facts {
        let columns = names
            .split_whitespace()
            .map(field)
            .collect::<Vec<_>>()
            .join(" || ' ' || ");
        let sql = format!("SELECT {columns} FROM {table} ORDER BY {order}");
        let rows = match &mut database {
            Some(client) => column::<String>(client, &sql),
            None => fake.query(&sql),
        };
        assert!(!rows.is_empty(), "{table}");
        lines.extend(rows);
    }
    lines.join("\n")
}

/// Replace full hashes inside JSON and text while preserving longer hex values.
fn without_commits(text: &str) -> String {
    let mut normalized = String::new();
    for part in text.split_inclusive(|c: char| !c.is_ascii_hexdigit()) {
        let hex = part.trim_end_matches(|c: char| !c.is_ascii_hexdigit());
        normalized.push_str(if hex.len() == 40 { "<commit>" } else { hex });
        normalized.push_str(&part[hex.len()..]);
    }
    normalized
}

fn stable_field(word: &str) -> String {
    if let Some((key, _)) = word.split_once('=')
        && key.ends_with("_at")
    {
        return format!("{key}=<time>");
    }
    let punctuation = ['.', ',', ':', ')'];
    let clean = word.trim_end_matches(punctuation);
    if let Some((minutes, seconds)) = clean.strip_suffix('s').and_then(|s| s.split_once('m'))
        && !minutes.is_empty()
        && seconds.len() == 2
        && minutes.bytes().all(|c| c.is_ascii_digit())
        && seconds.bytes().all(|c| c.is_ascii_digit())
    {
        return "<minutes>".into();
    }
    let mut parts = word.split('-').collect::<Vec<_>>();
    for part in &mut parts {
        let hash = part.trim_end_matches(punctuation);
        if hash.len() >= 7 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
            *part = "<commit>";
        }
    }
    parts.join("-")
}

fn without_times(line: &str) -> String {
    let Ok(Value::Object(mut record)) = serde_json::from_str(line) else {
        let fields = line.split(' ').map(stable_field);
        return fields.collect::<Vec<_>>().join(" ");
    };
    for key in ["started_at", "ended_at", "duration_ms", "elapsed_ms", "at"] {
        record.shift_remove(key);
    }
    let cwd = record.get("cwd").and_then(Value::as_str);
    if cwd.is_some_and(|path| path.contains("super-code-decision-")) {
        record.shift_remove("cwd");
    }
    Value::Object(record).to_string()
}

#[test]
fn report_punctuation_does_not_expose_wall_times_or_hide_a_changed_value() {
    let line = "0m01s. 2m34s, 4m02s: 123m06s) 7m2s 0m01x";
    let expected = "<minutes> <minutes> <minutes> <minutes> 7m2s 0m01x";
    assert_eq!(without_times(line), expected);
    let hash = "a".repeat(40);
    let report = format!("‹{hash}› {hash}0 {hash}");
    let expected = format!("‹<commit>› {hash}0 <commit>");
    assert_eq!(without_commits(&report), expected);
}

#[test]
fn projects_keep_independent_numbers_and_follow_repository_renames() {
    let Some(server) = server() else { return };
    let url = server.new_database("named_projects");
    let mut client = server.client("named_projects");
    let remote = "https://x-access-token:tok-never-kept@github.com/acme/widget.git";
    let nested = "ssh://git@git.example.com:2222/team/sub/tool.git/";
    let remotes = [
        (remote, "acme/widget"),
        ("git@github.com:acme/widget.git", "acme/widget"),
        (nested, "team/sub/tool"),
        ("/srv/git/mirror/gadget.git", "gadget"),
        ("", "work"),
    ];
    let mut fakes = Vec::new();
    for (remote, _) in remotes {
        record_new_fakes_in(Some(&url));
        let fake = project();
        record_new_fakes_in(None);
        fake.git("init -q");
        if !remote.is_empty() {
            git(&fake, &["remote", "add", "origin", remote]);
        }
        fake.stdout_of(&["run", "--purpose", "ask-claude", "x"]);
        fakes.push(fake);
    }
    let sql = "SELECT repo, id, host FROM runs ORDER BY started_at";
    let rows = client.query(sql, &[]).unwrap();
    assert_eq!(rows.len(), remotes.len());
    for (row, (remote, repo)) in rows.iter().zip(remotes) {
        assert_eq!(row.get::<_, String>(0), repo, "{remote}");
        assert_eq!(row.get::<_, i64>(1), 1);
        assert!(!row.get::<_, String>(2).is_empty());
    }
    let all = column::<String>(&mut client, "SELECT project::text FROM project");
    assert!(!all.join(" ").contains("tok-never-kept"));
    for fake in &fakes[..2] {
        fake.packets("new");
        fake.stdout_of(&["run", "--purpose", "ask-claude", "y"]);
    }
    let packets = "SELECT count(*) FROM packet JOIN project ON project.id = packet.project \
                 WHERE repo='acme/widget' AND job='1' GROUP BY project.id";
    assert_eq!(column::<i64>(&mut client, packets), [2, 2]);
    let clones = "SELECT array_agg(run.id ORDER BY run.id) FROM project JOIN run \
                ON run.project = project.id WHERE repo='acme/widget' GROUP BY project.id";
    assert_eq!(column::<Vec<i64>>(&mut client, clones), [[1, 2], [1, 2]]);
    fakes[3].git("remote set-url origin https://example.com/acme/gizmo");
    fakes[3].stdout_of(&["halt", "show"]);
    let renamed = "SELECT count(*) FROM runs WHERE repo='acme/gizmo'";
    assert_eq!(column::<i64>(&mut client, renamed), [1]);
}

#[test]
fn simultaneous_first_opens_share_one_project_id_per_store() {
    use std::sync::{Barrier, OnceLock};
    use super_code::store::{
        Store,
        place::{self, Kept},
    };

    let fake = Fake::without_vendor();
    let folder = fake.project_file(".super-code");
    // SQLite records the id in its new schema. For a remote store, the
    // project file must settle on one id before a server is contacted.
    for url in [None, Some("postgres://example.org/project")] {
        let start = Barrier::new(8);
        let identity = OnceLock::new();
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    start.wait();
                    let place = place::locate(&folder, url, None).unwrap();
                    let id = match &place.kept {
                        Kept::File(_) => Store::open(place).unwrap().project().id.clone(),
                        Kept::Database { id, .. } => id.clone(),
                    };
                    assert_eq!(identity.get_or_init(|| id.clone()), &id);
                });
            }
        });
    }
}

#[test]
fn a_late_release_cannot_clear_a_newer_master_stop() {
    use super_code::store::{Store, place};
    for url in [None, server().map(|s| s.new_database("master_stop"))] {
        let fake = Fake::without_vendor();
        let folder = fake.project_file(".super-code");
        let store = Store::open(place::locate(&folder, url.as_deref(), None).unwrap()).unwrap();
        let id = store
            .create_master("Build the app", "default", ".")
            .unwrap();
        let snapshot = || store.master(id).unwrap().unwrap();
        store.set_master_stop(&snapshot(), true).unwrap();
        let first = snapshot();
        store.set_master_stop(&first, false).unwrap();
        store.set_master_stop(&snapshot(), true).unwrap();
        assert!(store.set_master_stop(&first, false).is_err());
        assert!(snapshot().stopped);
        store.set_master_stop(&snapshot(), false).unwrap();
        assert!(!snapshot().stopped);
    }
}

#[test]
fn concurrent_initialization_migrates_once_and_newer_stores_are_refused() {
    let Some(server) = server() else { return };
    let fake = Fake::without_vendor();
    let url = server.new_database("made_at_once");
    let env = "SUPER_CODE_DATABASE_URL";
    let args = ["halt", "show"];
    let mut init = fake.command(&args);
    init.env(env, &url).stderr(std::process::Stdio::piped());
    let children = (0..8).map(|_| init.spawn().unwrap()).collect::<Vec<_>>();
    for child in children {
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{}", stderr_of(&output));
    }
    let mut client = server.client("made_at_once");
    let versions = "SELECT version FROM super_code_migration ORDER BY version";
    assert_eq!(
        column::<i32>(&mut client, versions),
        [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17]
    );
    let projects = "SELECT count(*) FROM project";
    assert_eq!(column::<i64>(&mut client, projects), [1]);
    let missing = "SELECT table_name::text FROM information_schema.tables t WHERE table_schema = 'public' \
        AND table_type = 'BASE TABLE' AND table_name NOT IN ('project', 'super_code_migration') AND NOT EXISTS \
        (SELECT 1 FROM information_schema.columns c WHERE c.table_schema = t.table_schema \
        AND c.table_name = t.table_name AND c.column_name = 'project' AND c.is_nullable = 'NO')";
    let unkeyed = column::<String>(&mut client, missing);
    assert!(unkeyed.is_empty(), "{unkeyed:?}");
    let own = format!("{url}?options=-csearch_path%3Dits_own");
    fake.super_code(&args).env(env, &own).assert().success();
    let schema = "SELECT count(*) FROM information_schema.tables WHERE table_schema = 'its_own'";
    assert!(column::<i64>(&mut client, schema)[0] > 5);
    let future = "INSERT INTO super_code_migration (version) VALUES (99)";
    client.batch_execute(future).unwrap();
    let refused = fake.super_code(&args).env(env, &url).assert().failure();
    let error = stderr_of(refused.get_output());
    assert_has(&error, &["newer than this super-code knows"]);
}

#[test]
fn existing_masters_upgrade_with_three_slots_and_keep_their_assignments() {
    use super_code::store::{Assignment, DATABASE_FILE, Store, place};

    let pg = server();
    for url in std::iter::once(None).chain(pg.map(|db| Some(db.new_database("prior_limit")))) {
        let fake = Fake::without_vendor();
        let folder = fake.project_file(".super-code");
        let open = || Store::open(place::locate(&folder, url.as_deref(), None).unwrap()).unwrap();
        let store = open();
        let id = store.create_master("Build an app", "default", ".").unwrap();
        let assignment = Assignment {
            master: id,
            request: "Build one part".into(),
            config: "default".into(),
            label: "App".into(),
        };
        assert!(store.assign_job("7", "jobs/7", &assignment).unwrap());
        store
            .set_master_stop(&store.master(id).unwrap().unwrap(), true)
            .unwrap();
        drop(store);

        let prior = "ALTER TABLE master DROP COLUMN job_limit;
                     ALTER TABLE master DROP COLUMN limit_approved_at;
                     DROP INDEX active_job;
                     DROP INDEX continued_run;";
        if url.is_some() {
            pg.unwrap()
                .client("prior_limit")
                .batch_execute(&format!(
                    "{prior} DELETE FROM super_code_migration WHERE version = 17;"
                ))
                .unwrap();
        } else {
            rusqlite::Connection::open(folder.join(DATABASE_FILE))
                .unwrap()
                .execute_batch(&format!("{prior} PRAGMA user_version = 20;"))
                .unwrap();
        }
        let upgraded = open();
        let master = upgraded.master(id).unwrap().unwrap();
        assert_eq!(master.job_limit, 3);
        assert!(master.limit_approved_at.is_none());
        assert!(master.stopped);
        assert_eq!(
            upgraded.assignments(id).unwrap(),
            [("7".to_string(), assignment)]
        );
        // Future callers must also record the approval when they raise the cap.
        let unapproved = "UPDATE master SET job_limit = 4";
        if url.is_some() {
            let error = pg
                .unwrap()
                .client("prior_limit")
                .batch_execute(unapproved)
                .unwrap_err();
            assert_eq!(
                error.code(),
                Some(&postgres::error::SqlState::CHECK_VIOLATION)
            );
        } else {
            let error = rusqlite::Connection::open(folder.join(DATABASE_FILE))
                .unwrap()
                .execute_batch(unapproved)
                .unwrap_err();
            assert_eq!(
                error.sqlite_error_code(),
                Some(rusqlite::ErrorCode::ConstraintViolation)
            );
        }
        assert_eq!(upgraded.master(id).unwrap().unwrap().job_limit, 3);
    }
}
