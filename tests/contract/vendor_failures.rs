//! Provides the contract of a vendor that fails or would change what it was asked
//! for — a failed run in the vendor's own words, and a model or effort refused before
//! the vendor starts — to support runs whose record is true so that no run says it
//! used a model or effort it did not.

use std::fs;

use serde_json::{Value, json};

use crate::support::{Fake, events, only, stderr_of, types};

/// Replays a stream in which the vendor reports a failure, with the exit
/// status the real vendor ended with, and returns the printed events.
fn failed_run(binary: &str, vendor: &str, fixture: &str) -> Vec<Value> {
    let fake = Fake::replaying(binary, fixture);
    fake.set("exit", "1");
    let output = fake
        .super_code(&[
            "run",
            "--purpose",
            &format!("ask-{vendor}"),
            "--model",
            "no-such-model",
            "--allow-inexact",
            "x",
        ])
        .output()
        .expect("super-code runs");
    assert_eq!(
        output.status.code(),
        Some(1),
        "a failed {vendor} run exits 1"
    );
    let error = stderr_of(&output);
    assert!(error.contains("run 1 ended as failed"), "{vendor}: {error}");
    events(&String::from_utf8_lossy(&output.stdout))
}

fn message(events: &[Value]) -> String {
    only(events, "error")["message"]
        .as_str()
        .expect("a message")
        .to_owned()
}

#[test]
fn a_vendor_that_fails_ends_its_run_as_failed_in_its_own_words() {
    let claude = failed_run("claude", "claude", "claude_bad_model.jsonl");
    assert!(
        message(&claude).contains("issue with the selected model (no-such-model)"),
        "claude's own words: {claude:?}"
    );
    assert_eq!(
        only(&claude, "result")["status"],
        "failed",
        "claude's run failed"
    );

    let codex = failed_run("codex", "codex", "codex_bad_model.jsonl");
    let errors: Vec<&Value> = codex
        .iter()
        .filter(|event| event["type"] == "error")
        .collect();
    assert_eq!(
        errors.len(),
        2,
        "the warning, and the failure once though Codex says it twice"
    );
    assert!(
        errors[1]["message"]
            .as_str()
            .expect("message")
            .contains("is not supported"),
        "codex's own words: {errors:?}"
    );

    let agy = failed_run("agy", "agy", "agy_bad_effort.jsonl");
    assert!(
        message(&agy).contains("has no \"max\" effort (available: low, medium, high, xhigh)"),
        "agy's own words: {agy:?}"
    );

    let copilot = failed_run("copilot", "copilot", "copilot_bad_model.jsonl");
    assert!(
        message(&copilot).contains("\"no-such-model\" is not available"),
        "copilot's own words: {copilot:?}"
    );

    // A vendor that says nothing gets an error from its stderr.
    let fake = Fake::replaying("cursor-agent", "cursor_tool.jsonl");
    fake.set("stdout", "");
    fake.set(
        "stderr",
        "Error: Authentication required. Please run 'agent login' first\n",
    );
    fake.set("exit", "1");
    let output = fake
        .super_code(&["run", "--purpose", "ask-cursor", "x"])
        .output()
        .expect("super-code runs");
    let cursor = events(&String::from_utf8_lossy(&output.stdout));
    assert_eq!(
        types(&cursor),
        ["started", "error", "result"],
        "cursor's events"
    );
    assert_eq!(
        cursor[1]["message"],
        "`cursor-agent` exited with status 1: Error: Authentication required. Please run \
         'agent login' first",
        "the error from cursor's stderr"
    );
    assert_eq!(
        (&cursor[2]["status"], &cursor[2]["exit_code"]),
        (&json!("failed"), &json!(1)),
        "cursor's result"
    );

    // A vendor that is not installed is named and leaves no run.
    let none = Fake::without_vendor();
    let error = none.refused(
        &[
            "run",
            "--purpose",
            "ask-copilot",
            "--model",
            "gpt-6-luna",
            "x",
        ],
        1,
    );
    assert!(
        error.contains("`copilot` is not on PATH, so GitHub Copilot CLI cannot run"),
        "a missing vendor: {error}"
    );
    assert_eq!(
        crate::support::listed_runs(&none),
        "",
        "no run is recorded for a missing vendor"
    );
}

/// Runs `super-code run` with `args` on a fake `binary`, expects a refusal that
/// starts no vendor and records no run, and returns the error.
fn refusal(binary: &str, fixture: &str, args: &[&str]) -> String {
    let fake = Fake::replaying(binary, fixture);
    let error = fake.refused(args, 1);
    assert_eq!(fake.args(), None, "the vendor must not start: {args:?}");
    assert_eq!(
        crate::support::listed_runs(&fake),
        "",
        "no run may be recorded: {args:?}"
    );
    error
}

fn run_args<'a>(purpose: &'a str, model: &'a str, effort: &'a str) -> [&'a str; 8] {
    [
        "run",
        "--purpose",
        purpose,
        "--model",
        model,
        "--effort",
        effort,
        "x",
    ]
}

#[test]
fn a_model_or_effort_a_vendor_would_change_is_refused_before_it_starts() {
    let claude = |model, effort| {
        refusal(
            "claude",
            "claude_tool.jsonl",
            &run_args("ask-claude", model, effort),
        )
    };
    assert_eq!(
        claude("claude-sonnet-4-6", "xhigh"),
        "error: claude cannot run model claude-sonnet-4-6 at effort xhigh; it accepts low, \
         medium, high, max for that model; pass --allow-inexact to run anyway\n",
        "claude: an effort the model would lower"
    );
    let unknown = claude("claude-3-haiku", "low");
    assert!(
        unknown.contains("does not know that model's levels")
            && unknown.contains("it accepts the aliases fable, opus, sonnet and haiku"),
        "claude: a model whose levels are unknown: {unknown}"
    );
    for model in ["opus", "sonnet[1m]", "claude-haiku-5-5", "claude-fable-5-2"] {
        let fake = Fake::replaying("claude", "claude_tool.jsonl");
        fake.stdout_of(&run_args("ask-claude", model, "max"));
    }

    let fake = Fake::replaying("codex", "codex_tool.jsonl");
    fs::write(
        fake.path("codex-home").join("models_cache.json"),
        r#"{"models":[{"slug":"gpt-small","supported_reasoning_levels":[{"effort":"low"},{"effort":"medium"}]}]}"#,
    )
    .expect("write catalog");
    let error = fake.refused(&run_args("ask-codex", "gpt-small", "high"), 1);
    assert!(
        error.contains("codex cannot run model gpt-small at effort high; it accepts low, medium"),
        "codex: an effort its catalog does not list: {error}"
    );
    // A model the catalog does not hold is left to Codex, which fails loudly.
    fake.stdout_of(&run_args("ask-codex", "gpt-other", "high"));

    let agy = refusal(
        "agy",
        "agy_tool.jsonl",
        &run_args("ask-agy", "gemini-4-hydrogen-low", "high"),
    );
    assert!(
        agy.contains("which states effort low, at effort high"),
        "agy: {agy}"
    );
    let planner = refusal(
        "agy",
        "agy_tool.jsonl",
        &run_args("ask-agy", "gemini-pro-orchestrator-neon", "medium"),
    );
    assert!(planner.contains("adjustable effort"), "agy: {planner}");
    for (model, effort, available) in [
        ("gemini-4-hydrogen", "max", "low, medium, high, xhigh"),
        ("gemini-4-neon-max", "max", "low, medium, high, xhigh"),
        ("gemini-4-carbon", "xhigh", "low, medium, high"),
    ] {
        let problem = refusal("agy", "agy_tool.jsonl", &run_args("ask-agy", model, effort));
        assert!(problem.contains(available), "{model}: {problem}");
    }

    let cursor = |model| {
        refusal(
            "cursor-agent",
            "cursor_tool.jsonl",
            &run_args("ask-cursor", model, "high"),
        )
    };
    let none = cursor("composer-2.5");
    assert!(
        none.contains("which names no effort, at effort high")
            && none.contains("such as gpt-5.4-high"),
        "cursor: a model that names no effort: {none}"
    );
    let other = cursor("gpt-5.5-extra-high");
    assert!(
        other.contains("which names effort xhigh, at effort high"),
        "cursor: {other}"
    );
    for (model, effort) in [
        ("gpt-5.5-extra-high", "xhigh"),
        ("gpt-5.4-xhigh", "xhigh"),
        ("claude-opus-4-8-thinking-max", "max"),
        ("claude-4.6-sonnet-medium-thinking", "medium"),
        (
            "claude-sonnet-5[thinking=true,context=1m,effort=high]",
            "high",
        ),
    ] {
        let fake = Fake::replaying("cursor-agent", "cursor_tool.jsonl");
        fake.stdout_of(&run_args("ask-cursor", model, effort));
    }

    // --allow-inexact runs it and records why.
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    let mut args = run_args("ask-claude", "claude-sonnet-4-6", "xhigh").to_vec();
    args.insert(7, "--allow-inexact");
    let output = fake.super_code(&args).output().expect("super-code runs");
    let reason = "claude cannot run model claude-sonnet-4-6 at effort xhigh; it accepts low, \
                  medium, high, max for that model";
    assert_eq!(
        stderr_of(&output),
        format!("warning: {reason}; running anyway\n"),
        "the warning of an inexact run"
    );
    let stream = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        only(&events(&stream), "started")["inexact"],
        reason,
        "the started event says why"
    );
    assert_eq!(fake.record("1")["inexact"], reason, "the record says why");

    // An effort outside the five words is refused by the command line.
    let words = Fake::replaying("claude", "claude_tool.jsonl")
        .refused(&run_args("ask-claude", "haiku", "ultra"), 2);
    assert!(
        words.contains("[possible values: low, medium, high, xhigh, max]"),
        "an effort outside the five words: {words}"
    );
}
