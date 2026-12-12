//! Provides the contract of the run store: what a run leaves in it, how every command
//! reads it back, and how a store of an older version is brought up to date, to
//! support a record that agents, `watch` and people all read so that a field that
//! moves or a store that will not open fails here.

use std::fs;

use rusqlite::Connection;
use serde_json::{Value, json};

use crate::support::{Fake, events, fixture_path, listed_runs, only};

const TWO_PURPOSES: &str = "\
code-lens: { vendor: claude, model: opus, effort: high }
code-clean-audit: { vendor: codex, model: gpt-5.6-terra, effort: xhigh }
";

fn started(stream: &str) -> Value {
    only(&events(stream), "started").clone()
}

#[test]
fn a_run_is_recorded_once_and_every_command_reads_it_the_same_way() {
    // A run of Claude, with a warning on stderr.
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.set("stderr", "a warning of the vendor\n");
    let printed = fake.stdout_of(&[
        "run",
        "--purpose",
        "ask-claude",
        "--model",
        "haiku",
        "--effort",
        "low",
        "the prompt\nof two lines",
    ]);

    // `show`: the summary and final message first.
    let record = fake.stdout_of(&["show", "1"]);
    let lines: Vec<&str> = record.lines().collect();
    assert!(
        lines[0].starts_with(
            "purpose=ask-claude label=- run=1 status=completed vendor=claude model=haiku effort=low started_at=20"
        ) && lines[0].ends_with("session_id=00000000-0000-4000-8000-000000000101"),
        "show's first line:\n{record}"
    );
    assert_eq!(lines[1], "final_message=done", "show's second line");
    assert!(
        lines[2].starts_with("exit_code=0 ended_at=20")
            && lines[2].ends_with("model_reported=claude-haiku-5-5 resumed_from=-"),
        "show's third line:\n{record}"
    );
    assert!(
        lines[3].starts_with("tokens_input=6 tokens_output="),
        "show's tokens:\n{record}"
    );
    assert_eq!(
        lines[4..],
        [
            "config=default config_file=config-default.yaml overridden=- skills=- skills_version=- skills_read=- skills_from=config",
            "inexact=-",
            &format!("cwd={}", fake.work().display()),
            "command=\"claude -p --output-format stream-json --verbose \
             --dangerously-skip-permissions --model haiku --effort low\"",
            "prompt=\"the prompt\\nof two lines\"",
        ],
        "show's other lines"
    );

    // `show --json`: every recorded fact.
    let json = fake.record("1");
    for (field, value) in [
        ("run", json!(1)),
        ("vendor", json!("claude")),
        ("model", json!("haiku")),
        ("effort", json!("low")),
        ("prompt", json!("the prompt\nof two lines")),
        ("cwd", json!(fake.work().display().to_string())),
        ("status", json!("completed")),
        ("exit_code", json!(0)),
        ("session_id", json!("00000000-0000-4000-8000-000000000101")),
        ("final_message", json!("done")),
    ] {
        assert_eq!(json[field], value, "show --json: {field}");
    }
    assert_eq!(json["command"][0], "claude", "show --json: command");
    assert!(
        json["cost_usd"].is_f64()
            && json["tokens_cache_read"].is_u64()
            && json["duration_ms"].is_u64(),
        "show --json: cost, cache and duration: {json}"
    );
    assert!(
        json["started_at"].as_str().expect("start") <= json["ended_at"].as_str().expect("end"),
        "show --json: a run ends after it starts"
    );

    // The stored events are the printed stream; the raw lines are the vendor's own.
    assert_eq!(
        fake.stdout_of(&["show", "1", "--events"]),
        printed,
        "show --events"
    );
    let raw = events(&fake.stdout_of(&["show", "1", "--raw"]));
    let fixture = fs::read_to_string(fixture_path("claude_tool.jsonl")).expect("fixture");
    let stdout_lines: Vec<&str> = raw
        .iter()
        .filter(|line| line["stream"] == "stdout")
        .map(|line| line["line"].as_str().expect("line"))
        .collect();
    assert_eq!(
        stdout_lines,
        fixture.lines().collect::<Vec<&str>>(),
        "show --raw: stdout"
    );
    assert!(
        raw.iter()
            .any(|line| line["stream"] == "stderr" && line["line"] == "a warning of the vendor"),
        "show --raw: stderr"
    );

    // the runs, newest first.
    fake.install("codex");
    fake.set("exit", "3");
    fake.super_code(&["run", "--purpose", "ask-codex", "x"])
        .assert()
        .failure();
    let all = listed_runs(&fake);
    let all: Vec<&str> = all.lines().collect();
    assert_eq!(all.len(), 2, "runs: {all:?}");
    assert!(
        all[0].starts_with("purpose=ask-codex label=- run=2 status=failed vendor=codex model=gpt-5.6-luna effort=low ")
            && all[1].starts_with("purpose=ask-claude label=- run=1 status=completed vendor=claude "),
        "runs, newest first: {all:?}"
    );

    // A run tells its agent its own id and the store, and records its parent, job and packet.
    fake.set("exit", "0");
    fake.super_code(&["run", "--purpose", "ask-claude", "x"])
        .env("SUPER_CODE_RUN", "41")
        .env("SUPER_CODE_JOB", "3")
        .env("SUPER_CODE_PACKET", "/jobs/3/o2")
        .env("SUPER_CODE_STORE", "relative-store")
        .assert()
        .success();
    let environment = fake.environment();
    assert!(
        environment.contains("SUPER_CODE_RUN=1\n")
            && environment.contains("SUPER_CODE_PACKET=/jobs/3/o2\n"),
        "the agent's own run and packet: {environment}"
    );
    let store = environment
        .lines()
        .find_map(|line| line.strip_prefix("SUPER_CODE_STORE="))
        .expect("the store is named");
    assert!(
        store.starts_with('/') && store.ends_with("/work/relative-store"),
        "a store named by a relative path reaches the agent as a real path: {store}"
    );
    let child = fake
        .super_code(&["show", "1", "--json"])
        .env("SUPER_CODE_STORE", "relative-store")
        .output()
        .expect("show");
    let child: Value = serde_json::from_slice(&child.stdout).expect("json");
    assert_eq!(
        (&child["parent"], &child["job"], &child["packet"]),
        (&json!(41), &json!("3"), &Value::Null),
        "the parent and job are recorded; a packet only by the key of one the store holds"
    );

    // With no store named, it is a git-ignored folder under the current directory.
    fake.super_code(&["run", "--purpose", "ask-claude", "x"])
        .env_remove("SUPER_CODE_STORE")
        .assert()
        .success();
    let default = fake.work().join(".super-code");
    assert!(default.join("runs.db").is_file(), "the default store");
    assert_eq!(
        fs::read_to_string(default.join(".gitignore")).expect("gitignore"),
        "*\n!.gitignore\n!config-*.yaml\n!policy.md\n",
        "the store's folder keeps its configs in git and nothing else"
    );

    // `show` names a run that is not recorded.
    let none = Fake::without_vendor();
    let empty = none.refused(&["show"], 1);
    assert!(
        empty.starts_with("error: no run is recorded in "),
        "show of an empty store: {empty}"
    );
    fake.stdout_of(&["show"]);
    let missing = fake.refused(&["show", "7"], 1);
    assert!(
        missing.starts_with("error: run 7 is not in "),
        "show of no run: {missing}"
    );
}

#[test]
fn the_purpose_label_and_overrides_of_a_run_are_recorded_beside_what_chose_them() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.install("codex");
    fake.write_config("default", TWO_PURPOSES);

    // The purpose alone decides vendor, model and effort.
    let stream = fake.stdout_of(&["run", "--purpose", "code-lens", "x"]);
    let args = fake.args().expect("the vendor was started");
    assert_eq!(
        &args[5..],
        ["--model", "opus", "--effort", "high"],
        "the purpose's model and effort"
    );
    let first = started(&stream);
    for (field, value) in [
        ("purpose", json!("code-lens")),
        ("config", json!("default")),
        ("config_file", json!("config-default.yaml")),
        ("vendor", json!("claude")),
        ("model", json!("opus")),
        ("effort", json!("high")),
        ("skills", json!([])),
    ] {
        assert_eq!(first[field], value, "the started event: {field}");
    }
    assert_eq!(first.get("overridden"), None, "no override");

    // A named config answers its own purposes and the default the rest.
    fake.write_config(
        "cheap",
        "code-lens: { vendor: claude, model: haiku, effort: low }\n",
    );
    let own =
        started(&fake.stdout_of(&["run", "--purpose", "code-lens", "--config", "cheap", "x"]));
    assert_eq!(
        (&own["model"], &own["config"], &own["config_file"]),
        (
            &json!("haiku"),
            &json!("cheap"),
            &json!("config-cheap.yaml")
        ),
        "the named config's own purpose"
    );
    let fallen = started(&fake.stdout_of(&[
        "run",
        "--purpose",
        "code-clean-audit",
        "--config",
        "cheap",
        "x",
    ]));
    assert_eq!(
        (&fallen["vendor"], &fallen["config"], &fallen["config_file"]),
        (
            &json!("codex"),
            &json!("cheap"),
            &json!("config-default.yaml")
        ),
        "a purpose the named config leaves out"
    );
    let record = fake.record("3");
    assert_eq!(
        (
            &record["config"],
            &record["config_file"],
            &record["purpose"]
        ),
        (
            &json!("cheap"),
            &json!("config-default.yaml"),
            &json!("code-clean-audit")
        ),
        "the record of the fallen-back run"
    );

    // An override replaces one field and is recorded beside the config's value.
    let stream = fake.stdout_of(&[
        "run",
        "--purpose",
        "code-lens",
        "--model",
        "sonnet",
        "--effort",
        "high",
        "--label",
        "auth module",
        "x",
    ]);
    let args = fake.args().expect("the vendor was started");
    assert_eq!(
        &args[5..],
        ["--model", "sonnet", "--effort", "high"],
        "the override's model"
    );
    let overridden = started(&stream);
    // The effort was stated but is the config's own, so it is no override.
    assert_eq!(
        (
            &overridden["model"],
            &overridden["overridden"],
            &overridden["label"]
        ),
        (
            &json!("sonnet"),
            &json!({"model": "opus"}),
            &json!("auth module")
        ),
        "the started event of an override with a label"
    );
    assert_eq!(
        fake.record("4")["overridden"],
        json!({"model": "opus"}),
        "the override is recorded"
    );
    let start = "purpose=code-lens label=\"auth module\" run=4 status=completed vendor=claude ";
    assert!(listed_runs(&fake).starts_with(start), "the label in runs");
    let shown = fake.stdout_of(&["show"]);
    assert!(
        shown.starts_with(start) && shown.contains(" overridden=model:opus "),
        "the label and override in show:\n{shown}"
    );
    assert_eq!(
        fake.record("4")["label"],
        "auth module",
        "the label in show --json"
    );

    // A label is a few words on one line.
    fake.stdout_of(&[
        "run",
        "--purpose",
        "code-lens",
        "--label",
        &"a".repeat(40),
        "x",
    ]);
    let long = fake.refused(
        &[
            "run",
            "--purpose",
            "code-lens",
            "--label",
            &"a".repeat(41),
            "x",
        ],
        2,
    );
    assert!(
        long.contains("a label has at most 40 characters; this one has 41"),
        "a long label: {long}"
    );
    let two = fake.refused(
        &["run", "--purpose", "code-lens", "--label", "one\ntwo", "x"],
        2,
    );
    assert!(
        two.contains("a label is a few words on one line"),
        "a label of two lines: {two}"
    );
}

/// A store of version 2 that holds one run, as super-code wrote it then.
fn store_of_version_2(folder: &std::path::Path) {
    let old = Connection::open(folder.join("runs.db")).expect("open");
    old.execute_batch(include_str!("../../src/store/sqlite/schema.sql"))
        .expect("tables");
    old.execute_batch(
        "DROP TABLE policy; DROP TABLE halt; DROP TABLE validated_commit; DROP TABLE job; DROP TABLE packet; DROP TABLE check_record; DROP TABLE project; \
         ALTER TABLE run DROP COLUMN parent; ALTER TABLE run DROP COLUMN job; \
         ALTER TABLE run DROP COLUMN packet; ALTER TABLE run DROP COLUMN tokens_from; \
         ALTER TABLE run DROP COLUMN skills_read; ALTER TABLE run DROP COLUMN step; \
         ALTER TABLE clean_step ADD COLUMN commit_hash TEXT; PRAGMA user_version = 2; \
         INSERT INTO run (purpose, config, config_file, skills, vendor, model, effort, \
         prompt, cwd, command, recorder_pid, started_at, status) VALUES ('p', 'default', \
         'f', '[]', 'claude', 'haiku', 'low', 'x', '/', '[]', 1, 'now', 'completed')",
    )
    .expect("an old store");
}

#[test]
fn a_store_of_an_older_version_keeps_its_runs_and_one_of_another_version_is_refused() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    let store = fake.path("store");
    fs::create_dir_all(&store).expect("store folder");
    store_of_version_2(&store);

    let runs = listed_runs(&fake);
    assert!(
        runs.starts_with("purpose=p label=- run=1 status=completed vendor=claude model=haiku "),
        "the old run is listed: {runs}"
    );
    assert_eq!(
        fake.stdout_of(&["halt", "show"]),
        "",
        "the store gained the halt table"
    );
    fake.stdout_of(&["run", "--purpose", "ask-claude", "x"]);
    assert_eq!(
        fake.record("2")["step"],
        Value::Null,
        "a new run is recorded with the new columns"
    );
    let upgraded = Connection::open(store.join("runs.db")).expect("open");
    let version: i64 = upgraded
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(version, 14, "the store is of the current version");
    let unread: i64 = upgraded
        .query_row(
            "SELECT count(*) FROM pragma_table_info('clean_step') WHERE name = 'commit_hash'",
            [],
            |row| row.get(0),
        )
        .expect("the columns");
    assert_eq!(unread, 0, "a column nothing reads is dropped");

    for version in [1, 99] {
        let other = Fake::without_vendor();
        let folder = other.path("store");
        fs::create_dir_all(&folder).expect("store folder");
        let connection = Connection::open(folder.join("runs.db")).expect("open");
        connection
            .execute_batch(&format!(
                "CREATE TABLE run (id INTEGER PRIMARY KEY); PRAGMA user_version = {version};"
            ))
            .expect("a store of another version");
        drop(connection);
        let refused = other.refused(&["show"], 1);
        assert!(
            refused.contains("was made by another version of super-code; move or delete it"),
            "a store of version {version}: {refused}"
        );
    }
}

#[test]
fn a_compact_handoff_keeps_session_and_result_and_records_every_tool_event() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    let compact = events(&fake.stdout_of(&[
        "run",
        "--purpose",
        "ask-claude",
        "--summary",
        "Check and report.",
    ]));
    let full = events(&fake.stdout_of(&["show", "1", "--events"]));
    assert!(full.len() > compact.len());
    assert_eq!(only(&compact, "started")["run"], 1);
    assert_eq!(
        only(&compact, "session")["session_id"],
        "00000000-0000-4000-8000-000000000101"
    );
    assert_eq!(only(&compact, "result")["final_message"], "done");
    assert!(full.iter().any(|event| event["type"] == "tool_call"));
    let expected: Vec<_> = full
        .into_iter()
        .filter(|event| {
            matches!(
                event["type"].as_str(),
                Some("started" | "session" | "error" | "result")
            )
        })
        .collect();
    assert_eq!(compact, expected);
}
