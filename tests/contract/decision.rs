//! Provides decision protocol checks, to support schema-bound answers
//! so that an invalid answer never leaks onto stdout.

use super::vendors::option;
use crate::support::streams::{agy_stream, claude_stream, codex_stream};
use crate::support::{Fake, listed_runs, stderr_of};
use serde_json::{Value, json};

const SCHEMA: &str = r#"{"type":"object","properties":{"verdict":{"enum":["yes","no"]},"reason":{"type":"string"}},"required":["verdict","reason"],"additionalProperties":false}"#;
const GOOD: &str = r#"{"verdict":"yes","reason":"it is"}"#;
const BAD: &str = r#"{"verdict":"maybe","reason":"unsure"}"#;

const ASK: [&str; 5] = ["decision", "--prompt", "Is 17 prime?", "--format", SCHEMA];

fn deciding(vendor: &str, model: &str) -> Fake {
    let fake = Fake::without_vendor();
    fake.install(vendor);
    let config = format!("system-1: {{ vendor: {vendor}, model: {model}, effort: low }}");
    fake.write_config("default", &config);
    fake
}

#[track_caller]
fn answered(command: &mut assert_cmd::Command) {
    let expected = format!("{GOOD}\n");
    command.assert().success().stdout(expected).stderr("");
}

fn schema_sent(fake: &Fake, flag: &str, schema: &str) -> String {
    let copy = format!(
        r#"schema=$(sed -n '/^{flag}$/{{n;p;}}' "$FAKE_CALL/args")
cp "$schema" "$FAKE_STATE/schema""#
    );
    fake.set("act", &copy);
    answered(fake.super_code(&ASK[..4]).arg(schema));
    fake.read_state("schema")
}

#[test]
fn claude_gets_only_the_schema_and_question_in_a_temporary_folder() {
    let fake = deciding("claude", "haiku");
    fake.set("stdout", &claude_stream(GOOD));
    answered(&mut fake.super_code(&ASK));
    let args = fake.args().unwrap();
    let schema = ["--json-schema", SCHEMA];
    let tools = ["--tools", "", "--strict-mcp-config"];
    let flags = [schema.as_slice(), &tools].concat();
    assert_eq!(args[args.len() - flags.len()..], flags);
    assert_eq!(fake.stdin(), ASK[2]);
    let dir = fake.vendor_directory();
    assert!(!dir.starts_with(fake.work()) && !dir.exists(), "{dir:?}");
    let run = "purpose=system-1 label=- run=1 status=completed";
    assert!(listed_runs(&fake).starts_with(run));
    fake.write("schema.json", SCHEMA);
    let mut from_file = fake.super_code(&["decision", "--format-file", "schema.json"]);
    answered(from_file.write_stdin("Is 19 prime?"));
    assert_eq!(fake.stdin(), "Is 19 prime?");
}

#[test]
fn invalid_schemas_print_one_error_and_start_nothing() {
    let fake = deciding("claude", "haiku");
    let json = "error: --format is not JSON: ";
    let invalid = "error: --format is not a usable JSON Schema: ";
    for (schema, error) in [("{\"type\":", json), (r#"{"type":"sentence"}"#, invalid)] {
        let mut ask = fake.super_code(&ASK[..4]);
        let failed = ask.arg(schema).assert().code(1).stdout("");
        let stderr = stderr_of(failed.get_output());
        assert!(stderr.starts_with(error), "{stderr}");
        assert_eq!(stderr.lines().count(), 1);
    }
    fake.rejects(&["decision", "--format-file", "absent.json"], "absent.json");
    assert_eq!(fake.args(), None);
    assert!(listed_runs(&fake).is_empty());
}

#[test]
fn codex_removes_refused_keywords_but_keeps_properties_with_the_same_name() {
    let fake = deciding("codex", "gpt-5.6-luna");
    fake.set("stdout", &codex_stream(GOOD));
    let unique = r#"{"type":"object","properties":{"verdict":{"enum":["yes","no"]},"reason":{"type":"string"},"uniqueItems":{"type":"array","uniqueItems":true,"items":{"uniqueItems":true}}},"required":["verdict","reason"]}"#;
    let schema = schema_sent(&fake, "--output-schema", unique);
    let sent: Value = serde_json::from_str(&schema).unwrap();
    let property = &sent["properties"]["uniqueItems"];
    assert_eq!(property, &json!({"type":"array","items":{}}));
    let args = fake.args().unwrap();
    assert!(args.contains(&"sandbox_mode=\"read-only\"".into()));
    assert!(!args.contains(&"--dangerously-bypass-approvals-and-sandbox".into()));
}

fn agy() -> Fake {
    deciding("agy", "gemini-4-hydrogen")
}

#[test]
fn sandboxed_agy_uses_the_structured_answer_before_drafts_or_fenced_text() {
    let fake = agy();
    let drafts = json!({"event":"result","result":{"status":"SUCCESS","response":format!("{BAD}\n{GOOD}\n"),
        "structured_output":{"verdict":"yes","reason":"it is"}}});
    fake.set("stdout", &format!("{drafts}\n"));
    assert_eq!(schema_sent(&fake, "--json-schema", SCHEMA), SCHEMA);
    assert_eq!(fake.calls(), 1);
    let args = fake.args().unwrap();
    assert_eq!(args[0], "--print=Is 17 prime?");
    assert!(args.contains(&"--sandbox".into()));
    assert!(args.contains(&"--disable-slash-commands".into()));
    assert!(!args.contains(&"--dangerously-skip-permissions".into()));
    let settings: Value = serde_json::from_str(option(&args, "--settings")).unwrap();
    let denied = settings["permissions"]["deny"].as_array().unwrap();
    assert!(denied.contains(&json!("command(*)")));
    let fenced = format!("Here it is:\n```json\n{GOOD}\n```\n");
    fake.set("stdout", &agy_stream(&fenced));
    answered(&mut fake.super_code(&ASK));
}

#[test]
fn schema_retry_keeps_session_truncates_label_and_names_the_invalid_field() {
    let fake = agy();
    fake.set("stdout-1", &agy_stream(BAD));
    fake.set("stdout-2", &agy_stream(GOOD));
    let label = "is seventeen a prime number, by trial?";
    answered(fake.super_code(&ASK).args(["--label", label]));
    let (args, _) = fake.call(2);
    let id = "c0ffee00-0000-4000-8000-000000000001";
    assert_eq!(option(&args, "--conversation"), id);
    let retry = "--print=That answer does not fit the schema: at /verdict: \"maybe\" is not one of \
         \"yes\" or \"no\". Answer again with one JSON value that fits it, and nothing else.";
    assert_eq!(args[0], retry);
    let runs = listed_runs(&fake);
    let mut lines = runs.lines();
    let second = "purpose=system-1 label=\"is seventeen a prime number, b…, retry 1\" run=2 status=completed";
    let first = format!("purpose=system-1 label=\"{label}\" run=1 status=completed");
    assert!(lines.next().unwrap().starts_with(second), "{runs}");
    assert!(lines.next().unwrap().starts_with(&first), "{runs}");
    assert!(fake.stdout_of(&["show", "1"]).contains(" step=ask"));
    let args = ["decision", "--label", &"x".repeat(41), "--format", SCHEMA];
    let long = fake.refused(&args, 2);
    assert!(long.contains("a label has at most 40 characters"));
}

#[test]
fn retries_stop_at_the_limit_or_immediately_on_vendor_failure() {
    let fake = agy();
    fake.set("stdout", &agy_stream("I think so."));
    let fault = "error: no decision: the answer holds no JSON value; `super-code show 2` gives the \
               record of the last attempt\n";
    let args = [&ASK[..], &["--retries", "1"]].concat();
    let failed = fake.super_code(&args).assert().code(1);
    failed.stdout("").stderr(fault);
    assert_eq!(fake.calls(), 2);
    let fake = agy();
    fake.set("stdout", "");
    fake.set("stderr", "not signed in\n");
    fake.set("exit", "3");
    let failed = fake.super_code(&ASK).assert().code(1).stdout("");
    let error = stderr_of(failed.get_output());
    let prefix = "error: no decision: the run failed: ";
    assert!(error.starts_with(prefix), "{error}");
    assert_eq!(error.lines().count(), 1);
    assert_eq!(fake.calls(), 1);
}
