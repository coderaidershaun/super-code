//! Provides refusals and failed streams, to support precise vendor diagnostics
//! so that a failed call is recorded and a rejected one never starts.

use super::vendors::tools;
use crate::support::{Fake, assert_has, events, listed_runs, only, stderr_of, types};

#[test]
fn vendor_failures_keep_vendor_words_and_deduplicate_repeated_errors() {
    let bad_effort = r#"has no "max" effort (available: low, medium, high, xhigh)"#;
    let claude = "issue with the selected model (no-such-model)";
    let copilot = r#""no-such-model" is not available"#;
    for (vendor, fixture, reason) in [
        ("claude", "bad_model", claude),
        ("codex", "bad_model", "is not supported"),
        ("agy", "bad_effort", bad_effort),
        ("copilot", "bad_model", copilot),
    ] {
        let fake = Fake::replaying(vendor, &format!("{vendor}_{fixture}.jsonl"));
        fake.set("exit", "1");
        let mut run = fake.super_code(&["run", "--purpose", &format!("ask-{vendor}")]);
        let args = ["--model", "no-such-model", "--allow-inexact", "x"];
        let failed = run.args(args).assert().code(1);
        let out = failed.get_output();
        assert_has(&stderr_of(out), &["run 1 ended as failed"]);
        let stream = events(&String::from_utf8_lossy(&out.stdout));
        let errors: Vec<_> = stream.iter().filter(|e| e["type"] == "error").collect();
        // Codex also emits an independent warning before the repeated failure.
        let count = if vendor == "codex" { 2 } else { 1 };
        assert_eq!(errors.len(), count, "{vendor}: {errors:?}");
        let last = errors.last().unwrap();
        assert_has(last["message"].as_str().unwrap(), &[reason]);
        assert_eq!(only(&stream, "result")["status"], "failed", "{vendor}");
        assert_eq!(fake.record("1")["status"], "failed", "{vendor}");
    }
}

#[test]
fn cursor_preserves_stream_errors_and_falls_back_to_stderr() {
    let fake = tools("cursor");
    let message = "Error: Authentication required. Please run 'agent login' first";
    fake.set("stderr", &format!("{message}\n"));
    fake.set("exit", "1");
    let stderr = format!("`cursor-agent` exited with status 1: {message}");
    let args = ["run", "--purpose", "ask-cursor", "x"];
    for (stdout, expected) in [
        ("", stderr.as_str()),
        (r#"{"type":"error"}"#, "cursor-agent reported an error"),
    ] {
        fake.set("stdout", stdout);
        let failed = fake.super_code(&args).assert().code(1);
        let stream = events(&String::from_utf8_lossy(&failed.get_output().stdout));
        assert_eq!(types(&stream), ["started", "error", "result"]);
        assert_eq!(stream[1]["message"], expected);
        assert_eq!(stream[2]["exit_code"], 1);
        assert_eq!(stream[2]["status"], "failed");
    }
}

#[test]
fn missing_copilot_leaves_no_run() {
    let none = Fake::without_vendor();
    let reason = "`copilot` is not on PATH, so GitHub Copilot CLI cannot run";
    none.rejects(&["run", "--purpose", "ask-copilot", "x"], reason);
    assert!(listed_runs(&none).is_empty());
}

#[test]
fn vendor_effort_must_match_model_or_catalog_before_start() {
    let reject = |vendor, model, effort| {
        let fake = tools(vendor);
        let result = fake.model_run(vendor, model, effort).assert().code(1);
        assert_eq!(fake.args(), None, "{model}");
        assert!(listed_runs(&fake).is_empty(), "{model}");
        stderr_of(result.get_output())
    };
    let levels = "low, medium, high, xhigh";
    let mismatch = "which states effort low, at effort high";
    let planner = "gemini-pro-orchestrator-neon";
    for (model, effort, reason) in [
        ("gemini-4-hydrogen-low", "high", mismatch),
        (planner, "medium", "adjustable effort"),
        ("gemini-4-hydrogen", "max", levels),
        ("gemini-4-neon-max", "max", levels),
        ("gemini-4-carbon", "xhigh", "low, medium, high"),
    ] {
        assert_has(&reject("agy", model, effort), &[reason]);
    }
    let unknown = reject("claude", "claude-3-haiku", "low");
    let aliases = "it accepts the aliases fable, opus, sonnet and haiku";
    assert_has(&unknown, &["does not know that model's levels", aliases]);
    let none = reject("cursor", "composer-2.5", "high");
    let named = reject("cursor", "gpt-5.5-extra-high", "high");
    let missing = "which names no effort, at effort high";
    assert_has(&none, &[missing, "such as gpt-5.4-high"]);
    assert_has(&named, &["which names effort xhigh, at effort high"]);
    let fake = tools("codex");
    let catalog = r#"{"models":[{"slug":"gpt-small","supported_reasoning_levels":[{"effort":"low"},{"effort":"medium"}]}]}"#;
    std::fs::write(fake.path("codex-home/models_cache.json"), catalog).unwrap();
    let codex = |model, effort| fake.model_run("codex", model, effort).assert();
    let failed = codex("gpt-small", "high").code(1);
    let reason = "codex cannot run model gpt-small at effort high; it accepts low, medium";
    assert_has(&stderr_of(failed.get_output()), &[reason]);
    assert_eq!(fake.calls(), 0);
    codex("gpt-small", "medium").success();
    codex("gpt-other", "high").success();
}

#[test]
fn aliases_and_embedded_efforts_are_accepted() {
    let accept = |vendor, model, effort| {
        let fake = tools(vendor);
        fake.model_run(vendor, model, effort).assert().success();
    };
    for model in ["opus", "sonnet[1m]", "claude-haiku-5-5", "claude-fable-5-2"] {
        accept("claude", model, "max");
    }
    let bracket = "claude-sonnet-5[thinking=true,context=1m,effort=high]";
    for (model, effort) in [
        ("gpt-5.5-extra-high", "xhigh"),
        ("gpt-5.4-xhigh", "xhigh"),
        ("claude-opus-4-8-thinking-max", "max"),
        ("claude-4.6-sonnet-medium-thinking", "medium"),
        (bracket, "high"),
    ] {
        accept("cursor", model, effort);
    }
}

#[test]
fn inexact_run_records_the_exact_refusal_as_a_warning() {
    let fake = tools("claude");
    let run = |effort| fake.model_run("claude", "claude-sonnet-4-6", effort);
    let invalid = run("ultra").assert().code(2);
    let values = "[possible values: low, medium, high, xhigh, max]";
    assert_has(&stderr_of(invalid.get_output()), &[values]);
    let reason = "claude cannot run model claude-sonnet-4-6 at effort xhigh; it accepts low, \
                medium, high, max for that model";
    let error = format!("error: {reason}; pass --allow-inexact to run anyway\n");
    run("xhigh").assert().code(1).stderr(error);
    assert_eq!(fake.calls(), 0);
    assert!(listed_runs(&fake).is_empty());
    let allowed = run("xhigh")
        .arg("--allow-inexact")
        .assert()
        .success()
        .stderr(format!("warning: {reason}; running anyway\n"));
    let stream = events(&String::from_utf8_lossy(&allowed.get_output().stdout));
    assert_eq!(only(&stream, "started")["inexact"], reason);
    assert_eq!(fake.record("1")["inexact"], reason);
}
