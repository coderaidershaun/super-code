//! Tests that a model or effort a vendor would drop, lower or cannot express is
//! refused before the vendor starts, and that the opt-out is recorded.

use crate::support::{Fake, events, only, stderr_of};

/// Runs `super-code run` with `args`, expects a refusal that starts no vendor
/// and records no run, and returns the error line.
fn refusal(fake: &Fake, args: &[&str]) -> String {
    let assert = fake.super_code(args).assert().failure().code(1);
    assert_eq!(fake.args(), None, "the vendor must not start");
    assert_eq!(
        crate::support::listed_runs(fake),
        "",
        "no run may be recorded"
    );
    stderr_of(assert.get_output())
}

#[test]
fn claude_refuses_an_effort_the_model_would_lower() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");

    let error = refusal(
        &fake,
        &[
            "run",
            "--purpose",
            "ask-claude",
            "--model",
            "claude-sonnet-4-6",
            "--effort",
            "xhigh",
            "x",
        ],
    );

    assert_eq!(
        error,
        "error: claude cannot run model claude-sonnet-4-6 at effort xhigh; it accepts low, \
         medium, high, max for that model; pass --allow-inexact to run anyway\n"
    );
}

#[test]
fn claude_refuses_an_effort_for_a_model_whose_levels_it_does_not_know() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");

    let unknown = refusal(
        &fake,
        &[
            "run",
            "--purpose",
            "ask-claude",
            "--model",
            "claude-3-haiku",
            "--effort",
            "low",
            "x",
        ],
    );

    assert!(
        unknown.contains("does not know that model's levels"),
        "{unknown}"
    );
    assert!(
        unknown.contains("it accepts the aliases fable, opus, sonnet and haiku"),
        "{unknown}"
    );
}

#[test]
fn claude_takes_every_effort_for_current_models_and_the_long_context_suffix() {
    for model in ["opus", "sonnet[1m]", "claude-haiku-5-5", "claude-fable-5-2"] {
        let fake = Fake::replaying("claude", "claude_tool.jsonl");
        fake.stdout_of(&[
            "run",
            "--purpose",
            "ask-claude",
            "--model",
            model,
            "--effort",
            "max",
            "x",
        ]);
    }
}

#[test]
fn codex_refuses_an_effort_its_model_catalog_does_not_list() {
    let fake = Fake::replaying("codex", "codex_tool.jsonl");
    std::fs::write(
        fake.path("codex-home").join("models_cache.json"),
        r#"{"models":[{"slug":"gpt-small","supported_reasoning_levels":[{"effort":"low"},{"effort":"medium"}]}]}"#,
    )
    .expect("write catalog");

    let error = refusal(
        &fake,
        &[
            "run",
            "--purpose",
            "ask-codex",
            "--model",
            "gpt-small",
            "--effort",
            "high",
            "x",
        ],
    );

    assert!(
        error.contains("codex cannot run model gpt-small at effort high; it accepts low, medium"),
        "{error}"
    );
    // A model the catalog does not hold is left to Codex, which fails loudly.
    fake.stdout_of(&[
        "run",
        "--purpose",
        "ask-codex",
        "--model",
        "gpt-other",
        "--effort",
        "high",
        "x",
    ]);
}

#[test]
fn agy_refuses_an_effort_that_contradicts_the_model_id() {
    let fake = Fake::replaying("agy", "agy_tool.jsonl");

    let error = refusal(
        &fake,
        &[
            "run",
            "--purpose",
            "ask-agy",
            "--model",
            "gemini-4-hydrogen-low",
            "--effort",
            "high",
            "x",
        ],
    );

    assert!(
        error.contains("which states effort low, at effort high"),
        "{error}"
    );
}

#[test]
fn cursor_refuses_an_effort_the_model_id_does_not_name() {
    let fake = Fake::replaying("cursor-agent", "cursor_tool.jsonl");

    let none = refusal(
        &fake,
        &[
            "run",
            "--purpose",
            "ask-cursor",
            "--model",
            "composer-2.5",
            "--effort",
            "high",
            "x",
        ],
    );
    let other = refusal(
        &fake,
        &[
            "run",
            "--purpose",
            "ask-cursor",
            "--model",
            "gpt-5.5-extra-high",
            "--effort",
            "high",
            "x",
        ],
    );

    assert!(
        none.contains("which names no effort, at effort high"),
        "{none}"
    );
    assert!(none.contains("such as gpt-5.4-high"), "{none}");
    assert!(
        other.contains("which names effort xhigh, at effort high"),
        "{other}"
    );
}

#[test]
fn cursor_reads_the_effort_from_each_form_of_model_id() {
    let accepted = [
        ("gpt-5.5-extra-high", "xhigh"),
        ("gpt-5.4-xhigh", "xhigh"),
        ("claude-opus-4-8-thinking-max", "max"),
        ("claude-4.6-sonnet-medium-thinking", "medium"),
        (
            "claude-sonnet-5[thinking=true,context=1m,effort=high]",
            "high",
        ),
    ];
    for (model, effort) in accepted {
        let fake = Fake::replaying("cursor-agent", "cursor_tool.jsonl");
        fake.stdout_of(&[
            "run",
            "--purpose",
            "ask-cursor",
            "--model",
            model,
            "--effort",
            effort,
            "x",
        ]);
    }
}

#[test]
fn allow_inexact_runs_a_refused_request_and_records_why() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");

    let assert = fake
        .super_code(&[
            "run",
            "--purpose",
            "ask-claude",
            "--model",
            "claude-sonnet-4-6",
            "--effort",
            "xhigh",
            "--allow-inexact",
            "x",
        ])
        .assert()
        .success();

    let output = assert.get_output();
    let reason = "claude cannot run model claude-sonnet-4-6 at effort xhigh; it accepts low, \
                  medium, high, max for that model";
    assert_eq!(
        stderr_of(output),
        format!("warning: {reason}; running anyway\n")
    );
    let stream = String::from_utf8(output.stdout.clone()).expect("utf8 stdout");
    assert_eq!(only(&events(&stream), "started")["inexact"], reason);
    let record = fake.stdout_of(&["show", "1", "--json"]);
    assert_eq!(events(&record)[0]["inexact"], reason);
}

#[test]
fn an_effort_outside_the_five_words_is_refused_by_the_command_line() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");

    let assert = fake
        .super_code(&[
            "run",
            "--purpose",
            "ask-claude",
            "--model",
            "haiku",
            "--effort",
            "ultra",
            "x",
        ])
        .assert()
        .failure()
        .code(2);

    let error = stderr_of(assert.get_output());
    assert!(
        error.contains("[possible values: low, medium, high, xhigh, max]"),
        "{error}"
    );
}

#[test]
fn a_vendor_that_is_not_installed_is_named_and_leaves_no_run() {
    let fake = Fake::without_vendor();

    let error = refusal(
        &fake,
        &[
            "run",
            "--purpose",
            "ask-copilot",
            "--model",
            "gpt-6-luna",
            "x",
        ],
    );

    assert!(
        error.contains("`copilot` is not on PATH, so GitHub Copilot CLI cannot run"),
        "{error}"
    );
}
