//! Provides the contract between the two back ends of the store, SQLite and Postgres,
//! and of the Postgres tables with what they hold, to support one store with two back
//! ends so that the same job leaves the same records in either, a project is named by
//! its repository, and the tables are made once however many commands meet them.

use serde_json::Value;

use crate::support::database::{record_new_fakes_in, server};
use crate::support::job::{
    VALIDATION, act, as_orchestrator, finish, git, project, started, with_remote,
};
use crate::support::{Fake, stderr_of};

#[test]
fn the_sqlite_and_the_postgres_store_give_back_the_same_records_of_one_job() {
    let Some(server) = server() else { return };
    let url = server.new_database("same_records");

    let on_file = told(None);
    let on_database = told(Some(&url));

    let mut client = server.client("same_records");
    let counts: Vec<i64> = ["runs", "packet", "check_record"]
        .iter()
        .map(|table| {
            let sql = format!("SELECT count(*) FROM {table}");
            client.query_one(&sql, &[]).expect("a count").get(0)
        })
        .collect();
    assert_eq!(counts, [4, 2, 8], "the job was recorded in the database");
    // The README's queries of the decisions run on what the job left.
    let readme = include_str!("../../README.md");
    let from = readme
        .find("-- which pattern, by which step")
        .expect("the README's decision queries");
    let block = &readme[from..from + readme[from..].find("```").expect("the block's end")];
    let answered: Vec<usize> = block
        .split(';')
        .filter(|sql| !sql.trim().is_empty())
        .map(|sql| client.query(sql, &[]).expect("a README query").len())
        .collect();
    assert_eq!(answered, [2, 1, 2], "rows of each README query");
    for (file, database) in on_file.lines().zip(on_database.lines()) {
        let same = file
            .chars()
            .zip(database.chars())
            .take_while(|(a, b)| a == b)
            .count();
        let from = same.saturating_sub(60);
        let part = |line: &str| line.chars().skip(from).take(160).collect::<String>();
        assert_eq!(part(file), part(database), "the stores differ");
        assert_eq!(file, database, "the stores differ");
    }
    assert_eq!(on_file.lines().count(), on_database.lines().count());
    assert!(
        on_file.contains("round 1")
            && on_file.contains("Pattern freehand")
            && on_file.contains("rung 2 of the ladder")
            && on_file.contains("o1 2 M1 2 -")
            && on_file.contains("o1 freehand 4 [] 2 0 1 0 1 0 0 "),
        "{on_file}"
    );
}

/// Everything a job of two packets left in the store, as the commands that
/// read it print it, with what differs between any two runs taken out.
fn told(url: Option<&str>) -> String {
    record_new_fakes_in(url);
    let (fake, packets) = started(VALIDATION, &[]);
    record_new_fakes_in(None);
    // o1 records its pattern, and two rounds that fail before the work is right:
    // the second names rung 2 of the ladder, a step-up.
    let (run, tree) = &packets[0];
    let pattern = [
        "check", "pattern", "freehand", "--step", "4", "--reason", "one file",
    ];
    told_by(&fake, *run, &pattern);
    std::fs::write(tree.join("out.txt"), "not yet\n").expect("work");
    let mut told = told_by(&fake, *run, &["check", "run"]);
    std::fs::write(tree.join("out.txt"), "nearly\n").expect("work");
    told.push_str(&told_by(&fake, *run, &["check", "run"]));
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    fake.stdout_of(&["packets", "merge", "1"]);
    // The clean-up records its plan, a change kept and each concern's outcome.
    let orchestrator = r#"
    super-code clean plan "prune, tests; freehand; prune by one tier-small agent" --concerns prune,tests
    super-code run --tier small --role reader --why "find what to prune" "Read." > /dev/null
    echo more >> out.txt
    super-code clean keep --concern prune --message "Say more." > /dev/null
    super-code clean outcome prune done
    super-code clean outcome tests nothing"#;
    act(&fake, orchestrator, "");
    with_remote(&fake);
    told.push_str(&fake.stdout_of(&["packets", "verify", "1"]));
    let newest: Value =
        serde_json::from_str(&fake.stdout_of(&["show", "--json"])).expect("a record");
    let runs = newest["run"].as_i64().expect("a run number");
    told.push_str(&fake.stdout_of(&["packets", "show", "1"]));
    for run in 1..=runs {
        let run = run.to_string();
        for flag in ["--json", "--events", "--raw"] {
            told.push_str(&fake.stdout_of(&["show", &run, flag]));
        }
    }
    fake.super_code(&["halt", "raise", "test-halt", "a halt to read back"])
        .output()
        .expect("halt raise");
    told.push_str(&fake.stdout_of(&["halt", "show"]));
    told.push_str(&outcomes(&fake, url));
    // The fake's folder, by its real path and by the one the test made.
    let folder = fake.path("");
    let real = folder.canonicalize().expect("the fake's folder");
    without_commits(&told)
        .replace(&real.display().to_string(), "<fake>/")
        .replace(&folder.display().to_string(), "<fake>/")
        .lines()
        .map(without_times)
        .collect::<Vec<String>>()
        .join("\n")
}

/// What either store holds that no command prints whole: the view of each
/// packet's outcome, the run each check judged, and the lines of each clean-up
/// step; one line for each row, `-` for nothing.
fn outcomes(fake: &Fake, url: Option<&str>) -> String {
    // Each query as SQLite reads it, then as Postgres does, every column as text.
    let queries = [
        (
            "SELECT packet, pattern, step, adds, rounds, first_pass, step_ups, step_ups_taken, \
             orchestrators, agents, resumes, cost_known, policy_hash, table_hash \
             FROM packet_outcome ORDER BY packet",
            "SELECT packet, pattern, step::text, adds::text, rounds::text, \
             first_pass::int::text, step_ups::text, step_ups_taken::text, orchestrators::text, \
             agents::text, resumes::text, cost_known::int::text, policy_hash, table_hash \
             FROM packet_outcome ORDER BY packet",
        ),
        (
            "SELECT packet, check_id, after_run FROM check_record ORDER BY id",
            "SELECT packet, check_id, after_run::text FROM check_record ORDER BY id",
        ),
        (
            "SELECT step, added, removed FROM clean_step ORDER BY position",
            "SELECT step, added::text, removed::text FROM clean_step ORDER BY position",
        ),
        (
            "SELECT packet, round, check_id, rung, taken_by FROM step_up ORDER BY id",
            "SELECT packet, round::text, check_id, rung::text, taken_by::text FROM step_up \
             ORDER BY id",
        ),
    ];
    let line = |values: Vec<Option<String>>| {
        let values: Vec<String> = values
            .into_iter()
            .map(|value| value.unwrap_or_else(|| "-".to_owned()))
            .collect();
        values.join(" ") + "\n"
    };
    let mut told = String::new();
    let Some(url) = url else {
        let store = rusqlite::Connection::open(fake.path("store/runs.db")).expect("the store");
        for (sql, _) in queries {
            let mut statement = store.prepare(sql).expect("a query");
            let columns = statement.column_count();
            let rows = statement.query_map([], |row| {
                let text = |at: usize| match row.get_ref(at)? {
                    rusqlite::types::ValueRef::Null => Ok(None),
                    rusqlite::types::ValueRef::Integer(number) => Ok(Some(number.to_string())),
                    other => Ok(Some(other.as_str()?.to_owned())),
                };
                Ok(line(
                    (0..columns).map(text).collect::<rusqlite::Result<_>>()?,
                ))
            });
            told.extend(rows.expect("rows").map(|row| row.expect("a row")));
        }
        return told;
    };
    let mut client = postgres::Client::connect(url, postgres::NoTls).expect("the database");
    for (_, sql) in queries {
        for row in client.query(sql, &[]).expect("a query") {
            told.push_str(&line((0..row.len()).map(|at| row.get(at)).collect()));
        }
    }
    told
}

/// What a command of o1's orchestrator, run `run`, prints.
fn told_by(fake: &Fake, run: i64, args: &[&str]) -> String {
    let output = as_orchestrator(fake, "o1", run, args)
        .output()
        .expect("the orchestrator's command");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// `text` with each full commit hash, 40 hex digits, as `<commit>`.
fn without_commits(text: &str) -> String {
    let mut out = String::new();
    let mut run = String::new();
    for c in text.chars().chain(['\n']) {
        if c.is_ascii_hexdigit() {
            run.push(c);
            continue;
        }
        out.push_str(if run.len() == 40 { "<commit>" } else { &run });
        run.clear();
        out.push(c);
    }
    out.pop();
    out
}

/// A commit's hash, which changes with the time it was made.
fn is_commit(word: &str) -> bool {
    word.len() >= 7 && word.chars().all(|c| c.is_ascii_hexdigit())
}

/// A line with what no two runs share taken out: the times of a record,
/// commits, and the folder a decision ran in, which is new each time.
fn without_times(line: &str) -> String {
    let Ok(Value::Object(mut record)) = serde_json::from_str::<Value>(line) else {
        let field = |part: &str| match part.split_once('=') {
            Some((key, _)) if key.ends_with("_at") => format!("{key}=<time>"),
            // A wall time, such as 0m01s, runs from a first start to a last end.
            _ if is_duration(part.trim_end_matches(['.', ',', ':', ')'])) => "<minutes>".to_owned(),
            _ => part
                .split('-')
                .map(
                    |piece| match is_commit(piece.trim_end_matches(['.', ',', ':', ')'])) {
                        true => "<commit>",
                        false => piece,
                    },
                )
                .collect::<Vec<&str>>()
                .join("-"),
        };
        return line
            .split(' ')
            .map(field)
            .collect::<Vec<String>>()
            .join(" ");
    };
    for key in ["started_at", "ended_at", "duration_ms", "elapsed_ms", "at"] {
        record.shift_remove(key);
    }
    if record
        .get("cwd")
        .and_then(Value::as_str)
        .is_some_and(|cwd| cwd.contains("super-code-decision-"))
    {
        record.shift_remove("cwd");
    }
    Value::Object(record).to_string()
}

#[test]
fn report_punctuation_does_not_expose_wall_times_or_hide_a_changed_value() {
    assert_eq!(
        without_times("0m01s. 2m34s, 4m02s: 123m06s) 7m2s 0m01x"),
        "<minutes> <minutes> <minutes> <minutes> 7m2s 0m01x"
    );
}

/// Match the precise minutes and two-digit seconds used by the report.
fn is_duration(word: &str) -> bool {
    word.strip_suffix('s')
        .and_then(|rest| rest.split_once('m'))
        .is_some_and(|(minutes, seconds)| {
            !minutes.is_empty()
                && seconds.len() == 2
                && (minutes.to_owned() + seconds)
                    .bytes()
                    .all(|b| b.is_ascii_digit())
        })
}

/// The repository each remote URL names, as the projects record it.
const REMOTES: [(&str, &str); 5] = [
    (
        "https://x-access-token:tok-never-kept@github.com/acme/widget.git",
        "acme/widget",
    ),
    ("git@github.com:acme/widget.git", "acme/widget"),
    (
        "ssh://git@git.example.com:2222/team/sub/tool.git/",
        "team/sub/tool",
    ),
    ("/srv/git/mirror/gadget.git", "gadget"),
    ("", "work"),
];

#[test]
fn projects_in_one_database_are_named_by_their_repository_and_never_share_numbers() {
    let Some(server) = server() else { return };
    let url = server.new_database("named_projects");

    // Each remote is a project of its own; with none, the folder names it.
    let fakes: Vec<Fake> = REMOTES
        .iter()
        .map(|(remote, _)| {
            record_new_fakes_in(Some(&url));
            let fake = project();
            record_new_fakes_in(None);
            git(&fake, &["init", "-q"]);
            if !remote.is_empty() {
                git(&fake, &["remote", "add", "origin", remote]);
            }
            fake.stdout_of(&["run", "--purpose", "ask-claude", "x"]);
            fake
        })
        .collect();
    let mut client = server.client("named_projects");
    let rows = client
        .query("SELECT repo, id, host FROM runs ORDER BY started_at", &[])
        .expect("the runs with their repository");
    let repos: Vec<String> = rows.iter().map(|row| row.get(0)).collect();
    let expected: Vec<&str> = REMOTES.iter().map(|(_, repo)| *repo).collect();
    assert_eq!(repos, expected);
    assert!(
        rows.iter().all(|row| row.get::<_, i64>(1) == 1),
        "each project's first run is 1"
    );
    assert!(rows.iter().all(|row| !row.get::<_, String>(2).is_empty()));
    let everything: String = client
        .query_one("SELECT string_agg(project::text, ' ') FROM project", &[])
        .expect("the projects")
        .get(0);
    assert!(!everything.contains("tok-never-kept"), "{everything}");

    // The first two are clones of one repository: one name, two projects,
    // each with its own job 1 and its own run numbers.
    for fake in &fakes[..2] {
        fake.stdout_of(&["packets", "new", "1"]);
        fake.stdout_of(&["run", "--purpose", "ask-claude", "y"]);
    }
    let packets: i64 = client
        .query_one(
            "SELECT count(*) FROM packet JOIN project ON project.id = packet.project \
             WHERE repo = 'acme/widget' AND job = '1'",
            &[],
        )
        .expect("the packets")
        .get(0);
    assert_eq!(packets, 4, "each clone has its own job 1 of two packets");
    let clones = client
        .query(
            "SELECT project.id, count(*), max(run.id) FROM project JOIN run \
             ON run.project = project.id WHERE repo = 'acme/widget' GROUP BY project.id",
            &[],
        )
        .expect("the clones");
    assert_eq!(clones.len(), 2);
    assert!(
        clones
            .iter()
            .all(|row| row.get::<_, i64>(1) == 2 && row.get::<_, i64>(2) == 2)
    );

    // A remote that changes renames the project at its next start, old rows and all.
    git(
        &fakes[3],
        &[
            "remote",
            "set-url",
            "origin",
            "https://example.com/acme/gizmo",
        ],
    );
    fakes[3].stdout_of(&["halt", "show"]);
    let renamed: i64 = client
        .query_one("SELECT count(*) FROM runs WHERE repo = 'acme/gizmo'", &[])
        .expect("the renamed runs")
        .get(0);
    assert_eq!(renamed, 1);
}

#[test]
fn the_tables_are_made_once_by_many_processes_at_once_and_a_newer_store_is_refused() {
    let Some(server) = server() else { return };
    let fake = Fake::without_vendor();
    let url = server.new_database("made_at_once");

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
    let mut client = server.client("made_at_once");
    let versions: Vec<i32> = client
        .query(
            "SELECT version FROM super_code_migration ORDER BY version",
            &[],
        )
        .expect("the versions")
        .iter()
        .map(|row| row.get(0))
        .collect();
    assert_eq!(versions, [1, 2, 3, 4, 5, 6, 7]);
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
             AND table_type = 'BASE TABLE' \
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
    fake.super_code(&["halt", "show"])
        .env("SUPER_CODE_DATABASE_URL", &own)
        .assert()
        .success();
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
