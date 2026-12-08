//! Provides the contract of `super-code decision`, the one call every quick choice
//! goes through, to support decisions any vendor can answer so that stdout is one
//! JSON value that fits the schema, or nothing and a failure, whichever vendor it is.

use serde_json::json;

use crate::support::Fake;
use crate::support::streams::{agy_stream, claude_stream, codex_stream};

const SCHEMA: &str = r#"{"type":"object","properties":{"verdict":{"enum":["yes","no"]},"reason":{"type":"string"}},"required":["verdict","reason"],"additionalProperties":false}"#;
const GOOD: &str = r#"{"verdict":"yes","reason":"it is"}"#;
const BAD: &str = r#"{"verdict":"maybe","reason":"unsure"}"#;

/// A fake `binary` that answers every decision, with `system-1` given to `vendor`.
fn deciding(binary: &str, vendor: &str, model: &str) -> Fake {
    let fake = Fake::without_vendor();
    fake.install(binary);
    let config = format!("system-1: {{ vendor: {vendor}, model: {model}, effort: low }}\n");
    fake.write_config("default", &config);
    fake
}

fn decide<'a>(extra: &[&'a str]) -> Vec<&'a str> {
    [
        &["decision", "--prompt", "Is 17 prime?", "--format", SCHEMA][..],
        extra,
    ]
    .concat()
}

#[test]
fn a_decision_prints_one_fitting_value_or_nothing_whichever_vendor_answers() {
    // Claude: the schema by its own option and no tools, in an empty folder that is removed.
    let fake = deciding("claude", "claude", "haiku");
    fake.set("stdout", &claude_stream(GOOD));
    let output = fake.super_code(&decide(&[])).output().expect("decision");
    assert_eq!(
        (
            String::from_utf8_lossy(&output.stdout).into_owned(),
            output.stderr.is_empty()
        ),
        (format!("{GOOD}\n"), true),
        "claude: the answer is the only line on stdout, and stderr is empty"
    );
    let args = fake.args().expect("claude ran");
    assert_eq!(
        args[args.len() - 5..],
        [
            "--json-schema",
            SCHEMA,
            "--tools",
            "",
            "--strict-mcp-config"
        ],
        "claude gets the schema by its own option and no tools"
    );
    assert_eq!(
        fake.stdin(),
        "Is 17 prime?",
        "claude's prompt is the text alone"
    );
    let directory = fake.vendor_directory();
    assert!(
        !directory.starts_with(fake.work()) && !directory.exists(),
        "claude works in an empty folder that is removed: {}",
        directory.display()
    );
    assert!(
        crate::support::listed_runs(&fake)
            .starts_with("purpose=system-1 label=- run=1 status=completed"),
        "the decision is a recorded run"
    );

    // The text from stdin and the schema from a file.
    let schema_file = fake.path("schema.json");
    std::fs::write(&schema_file, SCHEMA).expect("write schema");
    let from_files = fake
        .super_code(&[
            "decision",
            "--format-file",
            schema_file.to_str().expect("utf8 path"),
        ])
        .write_stdin("Is 19 prime?")
        .output()
        .expect("decision");
    assert_eq!(
        from_files.stdout,
        format!("{GOOD}\n").as_bytes(),
        "a schema from a file"
    );
    assert_eq!(fake.stdin(), "Is 19 prime?", "the text from stdin");

    // A format that is no schema is refused before the vendor starts.
    let refusing = deciding("claude", "claude", "haiku");
    for (format, error) in [
        ("{\"type\":", "error: --format is not JSON: "),
        (
            "{\"type\":\"sentence\"}",
            "error: --format is not a usable JSON Schema: ",
        ),
    ] {
        let output = refusing
            .super_code(&["decision", "--prompt", "Is 17 prime?", "--format", format])
            .output()
            .expect("decision");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.code() == Some(1)
                && output.stdout.is_empty()
                && stderr.starts_with(error)
                && stderr.lines().count() == 1,
            "{format}: {stderr}"
        );
    }
    assert_eq!(refusing.args(), None, "a refused format starts no vendor");
    assert_eq!(
        crate::support::listed_runs(&refusing),
        "",
        "a refused format records no run"
    );

    // Codex: the schema as a file without the keywords strict mode refuses,
    // and a shell that only reads.
    let fake = deciding("codex", "codex", "gpt-5.6-luna");
    fake.set("stdout", &codex_stream(GOOD));
    fake.set(
        "act",
        "schema=$(sed -n '/^--output-schema$/{n;p;}' \"$FAKE_STATE/args\"); cp \"$schema\" \"$FAKE_STATE/schema\"\n",
    );
    let unique = r#"{"type":"object","properties":{"verdict":{"enum":["yes","no"]},"reason":{"type":"string"},"uniqueItems":{"type":"array","uniqueItems":true,"items":{"uniqueItems":true}}},"required":["verdict","reason"]}"#;
    let stdout = fake.stdout_of(&["decision", "--prompt", "Is 17 prime?", "--format", unique]);
    assert_eq!(stdout, format!("{GOOD}\n"), "codex's answer");
    let args = fake.args().expect("codex ran");
    assert!(
        !args.contains(&"--dangerously-bypass-approvals-and-sandbox".to_owned())
            && args.contains(&"sandbox_mode=\"read-only\"".to_owned()),
        "codex decides in a shell that only reads: {args:?}"
    );
    let sent: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(fake.path("state/schema")).expect("the schema file"),
    )
    .expect("json");
    assert_eq!(
        sent["properties"]["uniqueItems"],
        json!({"type": "array", "items": {}}),
        "a refused keyword is taken out, but a property of that name stays"
    );

    // Antigravity: the schema in the prompt, the answer found inside prose and a fence.
    let fake = deciding("agy", "agy", "gemini-4-hydrogen");
    fake.set(
        "stdout",
        &agy_stream(&format!("Here it is:\n```json\n{GOOD}\n```\n")),
    );
    let stdout = fake.stdout_of(&["decision", "--format", SCHEMA, "--prompt", "Is 17 prime?"]);
    assert_eq!(
        stdout,
        format!("{GOOD}\n"),
        "agy's answer is found inside the fence"
    );
    let args = fake.args().expect("agy ran").join("\n");
    assert!(
        args.contains(&format!(
            "--print=Is 17 prime?\n\nAnswer with one JSON value that fits this JSON Schema, and \
             nothing else: no prose, no code fence.\n{SCHEMA}\n"
        )) && !args.contains("--json-schema"),
        "agy gets the schema in the prompt: {args}"
    );

    // An answer that does not fit is sent back to the same session; each try
    // is a run, and a label keeps its words.
    let fake = deciding("agy", "agy", "gemini-4-hydrogen");
    fake.set("stdout-1", &agy_stream(BAD));
    fake.set("stdout-2", &agy_stream(GOOD));
    let label = "is seventeen a prime number, by trial?";
    let stdout = fake.stdout_of(&decide(&["--label", label]));
    assert_eq!(stdout, format!("{GOOD}\n"), "the second answer fits");
    let (args, _) = fake.call(2);
    let session = args
        .iter()
        .position(|arg| arg == "--conversation")
        .expect("the option");
    assert_eq!(
        args[session + 1],
        "c0ffee00-0000-4000-8000-000000000001",
        "the retry resumes the session"
    );
    assert_eq!(
        args[0],
        "--print=That answer does not fit the schema: at /verdict: \"maybe\" is not one of \
         \"yes\" or \"no\". Answer again with one JSON value that fits it, and nothing else.",
        "the retry says what does not fit"
    );
    let runs = crate::support::listed_runs(&fake);
    let lines: Vec<&str> = runs.lines().collect();
    assert!(
        lines[0].starts_with("purpose=system-1 label=\"is seventeen a prime number, b…, retry 1\" run=2 status=completed")
            && lines[1].starts_with(&format!("purpose=system-1 label=\"{label}\" run=1 status=completed")),
        "each try is a run, newest first, its label kept: {runs}"
    );
    assert!(
        fake.stdout_of(&["show", "1"]).contains(" step=ask"),
        "a labelled question is an agent's own"
    );
    let long = fake.refused(
        &["decision", "--label", &"x".repeat(41), "--format", SCHEMA],
        2,
    );
    assert!(
        long.contains("a label has at most 40 characters"),
        "a long label: {long}"
    );

    // No fitting answer within the retries fails with an empty stdout.
    let fake = deciding("agy", "agy", "gemini-4-hydrogen");
    fake.set("stdout", &agy_stream("I think so."));
    let output = fake
        .super_code(&decide(&["--retries", "1"]))
        .output()
        .expect("decision");
    assert_eq!(
        (
            output.status.code(),
            output.stdout.is_empty(),
            String::from_utf8_lossy(&output.stderr).into_owned()
        ),
        (
            Some(1),
            true,
            "error: no decision: the answer holds no JSON value; `super-code show 2` gives the \
             record of the last attempt\n"
                .to_owned()
        ),
        "no fitting answer"
    );
    assert_eq!(fake.calls(), 2, "the first try and one retry");

    // A vendor run that fails is not asked again.
    let fake = deciding("agy", "agy", "gemini-4-hydrogen");
    fake.set("stdout", "");
    fake.set("stderr", "not signed in\n");
    fake.set("exit", "3");
    let stderr = fake.refused(&decide(&[]), 1);
    assert!(
        stderr.starts_with("error: no decision: the run failed: ") && stderr.lines().count() == 1,
        "a failed run: {stderr}"
    );
    assert_eq!(fake.calls(), 1, "a failed run is not asked again");
}
