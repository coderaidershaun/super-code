//! Provides run-store checks, to support reliable handoffs so that the stream,
//! human summary and persisted record agree across configuration and schema changes.

use super::vendors::tools;
use crate::support::{Fake, assert_has, events, listed_runs, only, stdout, types};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::fs;

pub(super) const TWO_PURPOSES: &str = "\
code-lens: { vendor: claude, model: opus, effort: high }
code-clean-audit: { vendor: codex, model: gpt-5.6-terra, effort: xhigh }
";

const CLAUDE: [&str; 4] = ["run", "--purpose", "ask-claude", "x"];
const SESSION: &str = "00000000-0000-4000-8000-000000000101";

#[track_caller]
fn fields(actual: &Value, expected: &Value) {
    for (key, value) in expected.as_object().unwrap() {
        assert_eq!(&actual[key], value, "{key}: {actual}");
    }
}

#[test]
fn show_and_json_preserve_the_run_and_both_raw_streams() {
    let fake = tools("claude");
    let stderr = "a warning of the vendor\n";
    fake.set("stderr", stderr);
    let prompt = "the prompt\nof two lines";
    let mut run = fake.super_code(&CLAUDE[..3]);
    run.args(["--model", "haiku", "--effort", "low", prompt]);
    let printed = stdout(run);
    let record = fake.stdout_of(&["show", "1"]);
    let lines: Vec<_> = record.lines().collect();
    let first = "purpose=ask-claude label=- run=1 status=completed vendor=claude model=haiku effort=low started_at=20";
    assert!(lines[0].starts_with(first) && lines[0].ends_with(&format!("session_id={SESSION}")));
    assert_eq!(lines[1], "final_message=done");
    assert!(lines[2].starts_with("exit_code=0 ended_at=20"));
    assert!(lines[2].ends_with("model_reported=claude-haiku-5-5 resumed_from=-"));
    assert!(lines[3].starts_with("tokens_input=6 tokens_output=219 "));
    let cwd = fake.work();
    let rest = [
        "config=default config_file=config-default.yaml overridden=- skills=- skills_version=- skills_read=- skills_from=config",
        "inexact=-",
        &format!("cwd={}", cwd.display()),
        "command=\"claude -p --output-format stream-json --verbose --dangerously-skip-permissions --model haiku --effort low\"",
        "prompt=\"the prompt\\nof two lines\"",
    ];
    assert_eq!(lines[4..], rest);
    let row = fake.record("1");
    fields(
        &row,
        &json!({
            "run":1,"vendor":"claude","model":"haiku","effort":"low","prompt":prompt,"cwd":cwd,
            "status":"completed","exit_code":0,"session_id":SESSION,"final_message":"done",
            "cost_usd":0.00428915,"tokens_cache_read":63345
        }),
    );
    assert_eq!(row["command"][0], "claude");
    assert!(row["duration_ms"].is_u64());
    assert!(row["started_at"].as_str().unwrap() <= row["ended_at"].as_str().unwrap());
    assert_eq!(fake.stdout_of(&["show", "1", "--events"]), printed);
    fake.assert_raw("claude_tool.jsonl", stderr);
    fake.install("codex");
    fake.set("exit", "3");
    fake.super_code(&["run", "--purpose", "ask-codex", "x"])
        .assert()
        .failure();
    let runs = listed_runs(&fake);
    let failed =
        "purpose=ask-codex label=- run=2 status=failed vendor=codex model=gpt-5.6-luna effort=low ";
    assert!(runs.starts_with(failed));
    let older = runs.lines().skip(1).collect::<Vec<_>>();
    assert_eq!(older, [lines[0]]);
    let missing = fake.refused(&["show", "7"], 1);
    assert!(missing.starts_with("error: run 7 is not in "));
}

#[test]
fn relative_and_default_stores_keep_a_child_run_separate_from_its_parent() {
    let fake = tools("claude");
    let empty = fake.refused(&["show"], 1);
    assert!(empty.starts_with("error: no run is recorded in "));
    fake.super_code(&CLAUDE)
        .env("SUPER_CODE_RUN", "41")
        .env("SUPER_CODE_JOB", "3")
        .env("SUPER_CODE_PACKET", "/jobs/3/o2")
        .env("SUPER_CODE_STORE", "relative-store")
        .assert()
        .success();
    let store = fake.work().join("relative-store");
    let path = format!("SUPER_CODE_STORE={}\n", store.display());
    let env = fake.environment();
    let packet = "SUPER_CODE_PACKET=/jobs/3/o2\n";
    assert_has(&env, &["SUPER_CODE_RUN=1\n", packet, &path]);
    let mut show = fake.super_code(&["show", "1", "--json"]);
    show.env("SUPER_CODE_STORE", "relative-store");
    let child: Value = serde_json::from_str(&stdout(show)).unwrap();
    fields(&child, &json!({"parent":41,"job":"3","packet":null}));
    fake.super_code(&CLAUDE)
        .env_remove("SUPER_CODE_STORE")
        .assert()
        .success();
    assert!(fake.project_file(".super-code/runs.db").is_file());
    let expected = "*\n!.gitignore\n!config-*.yaml\n!policy.md\n";
    assert_eq!(fake.read(".super-code/.gitignore"), expected);
}

#[test]
fn config_fallback_and_explicit_overrides_match_the_recorded_source() {
    let fake = tools("claude");
    fake.install("codex");
    fake.write_config("default", TWO_PURPOSES);
    fake.write_config("cheap", super::configs::LENS);
    let start = |args: &[&str], expected: Value| {
        let stream = events(&fake.stdout_of(args));
        let event = only(&stream, "started");
        fields(event, &expected);
        fields(&fake.record(&event["run"].to_string()), &expected);
        event.clone()
    };
    let defaults = json!({
        "purpose":"code-lens","config":"default","config_file":"config-default.yaml",
        "vendor":"claude","model":"opus","effort":"high","skills":[]
    });
    let first = start(&["run", "--purpose", "code-lens", "x"], defaults);
    assert_eq!(first.get("overridden"), None);
    let configured = ["--model", "opus", "--effort", "high"];
    assert_eq!(fake.args().unwrap()[5..], configured);
    let cheap = |purpose| ["run", "--purpose", purpose, "--config", "cheap", "x"];
    let own = json!({"config":"cheap","model":"haiku","config_file":"config-cheap.yaml"});
    let fallback = json!({
        "config":"cheap","vendor":"codex","config_file":"config-default.yaml",
        "purpose":"code-clean-audit"
    });
    start(&cheap("code-lens"), own);
    start(&cheap("code-clean-audit"), fallback);
    let flags = ["--model", "sonnet", "--effort", "high"];
    let run = &["run", "--purpose", "code-lens"][..];
    let args = [run, &flags, &["--label", "auth module", "x"]].concat();
    let change = json!({"model":"sonnet","overridden":{"model":"opus"},"label":"auth module"});
    start(&args, change);
    assert_eq!(fake.args().unwrap()[5..], flags);
    let label = "purpose=code-lens label=\"auth module\" run=4 status=completed vendor=claude ";
    assert!(listed_runs(&fake).starts_with(label));
    let shown = fake.stdout_of(&["show"]);
    assert!(shown.starts_with(label) && shown.contains(" overridden=model:opus "));
}

#[test]
fn labels_are_limited_by_characters_and_cannot_span_lines() {
    let fake = tools("claude");
    fn label(text: &str) -> [&str; 6] {
        ["run", "--purpose", "ask-claude", "--label", text, "x"]
    }
    fake.stdout_of(&label(&"é".repeat(40)));
    let length = "a label has at most 40 characters; this one has 41";
    let lines = "a label is a few words on one line";
    for (text, error) in [("é".repeat(41), length), ("one\ntwo".into(), lines)] {
        assert_has(&fake.refused(&label(&text), 2), &[error]);
    }
    assert_eq!(fake.calls(), 1);
}

fn database(fake: &Fake) -> Connection {
    fs::create_dir_all(fake.path("store")).unwrap();
    Connection::open(fake.path("store/runs.db")).unwrap()
}

#[test]
fn sqlite_upgrades_v2_without_losing_history_and_refuses_unknown_versions() {
    let fake = tools("claude");
    let old = database(&fake);
    old.execute_batch(include_str!("../../src/store/sqlite/schema.sql"))
        .expect("tables");
    old.execute_batch(
        "DROP TABLE policy; DROP TABLE halt; DROP TABLE validated_commit; DROP TABLE job; DROP TABLE packet; DROP TABLE check_record; DROP TABLE project; \
         ALTER TABLE run DROP COLUMN boot_id; ALTER TABLE run DROP COLUMN native_session_ids; ALTER TABLE run DROP COLUMN vendor_pid; \
         ALTER TABLE run DROP COLUMN interruption; ALTER TABLE run DROP COLUMN parent; ALTER TABLE run DROP COLUMN job; \
         ALTER TABLE run DROP COLUMN packet; ALTER TABLE run DROP COLUMN tokens_from; \
         ALTER TABLE run DROP COLUMN skills_read; ALTER TABLE run DROP COLUMN step; \
         ALTER TABLE clean_step ADD COLUMN commit_hash TEXT; PRAGMA user_version = 2; \
         INSERT INTO run (purpose, config, config_file, skills, vendor, model, effort, \
         prompt, cwd, command, recorder_pid, started_at, status) VALUES ('p', 'default', \
         'f', '[]', 'claude', 'haiku', 'low', 'x', '/', '[]', 1, 'now', 'completed')",
    )
    .expect("an old store");
    drop(old);
    let old = "purpose=p label=- run=1 status=completed vendor=claude model=haiku ";
    assert!(listed_runs(&fake).starts_with(old));
    assert_eq!(fake.stdout_of(&["halt", "show"]), "");
    fake.stdout_of(&CLAUDE);
    assert_eq!(fake.record("2")["step"], Value::Null);
    assert_eq!(fake.query::<i64>("PRAGMA user_version"), [20]);
    let obsolete =
        "SELECT count(*) FROM pragma_table_info('clean_step') WHERE name = 'commit_hash'";
    assert_eq!(fake.query::<i64>(obsolete), [0]);
    for version in [1, 99] {
        let other = Fake::without_vendor();
        let table = "CREATE TABLE run (id INTEGER PRIMARY KEY)";
        let sql = format!("{table}; PRAGMA user_version = {version};");
        database(&other).execute_batch(&sql).unwrap();
        let reason = "uses an unsupported store version. Keep the database and open it with a compatible version of super-code";
        other.rejects(&["show"], reason);
        assert_eq!(other.query::<i64>("PRAGMA user_version"), [version]);
    }
}

#[test]
fn sqlite_preserves_mail_and_receipts_when_jobs_gain_an_inbox() {
    let fake = tools("claude");
    fake.stdout_of(&CLAUDE);
    database(&fake)
        .execute_batch(
            "DROP TABLE agent_message;
             CREATE TABLE agent_message (
                id INTEGER PRIMARY KEY, recipient INTEGER NOT NULL REFERENCES run(id),
                sender INTEGER REFERENCES run(id), body TEXT NOT NULL,
                sent_at TEXT NOT NULL, read_at TEXT
             );
             CREATE INDEX inbox ON agent_message(recipient, read_at, id);
             INSERT INTO agent_message VALUES(12, 1, NULL, 'kept', 'then', 'later'),
                                             (13, 1, NULL, 'pending', 'now', NULL);
             PRAGMA user_version = 17;",
        )
        .unwrap();
    let pending = events(&fake.stdout_of(&["inbox", "--peek", "1"]));
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0]["id"], 13);
    assert_eq!(pending[0]["body"], "pending");
    let history = events(&fake.stdout_of(&["inbox", "--peek", "1", "--all"]));
    assert_eq!(history[0]["read_at"], "later");
    assert_eq!(history[1], pending[0]);
    assert_eq!(fake.query::<i64>("PRAGMA user_version"), [20]);
}

#[test]
fn compact_handoff_omits_tools_but_keeps_their_full_history_in_the_store() {
    let fake = tools("claude");
    let run = ["run", "--purpose", "ask-claude", "--summary", "Check."];
    let compact = events(&fake.stdout_of(&run));
    let full = events(&fake.stdout_of(&["show", "1", "--events"]));
    assert_eq!(types(&compact), ["started", "session", "result"]);
    assert_eq!(compact[0]["run"], 1);
    assert_eq!(compact[1]["session_id"], SESSION);
    assert_eq!(compact[2]["final_message"], "done");
    assert_eq!(types(&full).join(" "), super::vendors::TWO_TOOLS);
    assert_eq!(compact, [full[0].clone(), full[1].clone(), full[7].clone()]);
}
