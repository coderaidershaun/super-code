//! Tests that an agent with no prior knowledge learns the vendors, what is
//! installed, and each vendor's models and efforts from `super-code` itself.

use std::fs;

use crate::support::Fake;

#[test]
fn vendors_lists_the_five_with_what_is_installed_and_how_to_run_one() {
    let fake = Fake::without_vendor();
    fake.install("claude");
    fake.install("cursor-agent");

    let listed = fake.stdout_of(&["vendors"]);

    let expected = "\
vendor=claude installed=yes version=9.8.7 binary=claude proof=real-run title=\"Claude Code\"
vendor=codex installed=no version=- binary=codex proof=real-run title=\"Codex CLI\"
vendor=agy installed=no version=- binary=agy proof=real-run title=\"Antigravity CLI\"
vendor=cursor installed=yes version=9.8.7 binary=cursor-agent proof=documentation title=\"Cursor CLI\"
vendor=copilot installed=no version=- binary=copilot proof=documentation title=\"GitHub Copilot CLI\"
efforts=low,medium,high,xhigh,max
purpose=ask-agy vendor=agy model=gemini-4-hydrogen effort=low skills=-
purpose=ask-claude vendor=claude model=haiku effort=low skills=-
purpose=ask-codex vendor=codex model=gpt-5.6-luna effort=low skills=-
purpose=ask-copilot vendor=copilot model=gpt-6-luna effort=low skills=-
purpose=ask-cursor vendor=cursor model=gpt-5.4-low effort=low skills=-
run: super-code run --purpose <purpose> [--label \"<few words>\"] \"<prompt>\"
models: super-code vendors <vendor>
";
    assert_eq!(listed, expected);
}

#[test]
fn vendors_agy_folds_the_cli_model_list_into_base_models_with_their_efforts() {
    let fake = Fake::without_vendor();
    fake.install("agy");
    fake.set(
        "models",
        "Fetching available models...\n\
         gemini-4-hydrogen-high\tGemini 4 Hydrogen (High)\n\
         gemini-4-hydrogen-xhigh\tGemini 4 Hydrogen (XHigh)\n\
         gemini-4-hydrogen-low\tGemini 4 Hydrogen (Low)\n\
         gemini-pro-orchestrator\tOrchestrator (Carbon)\n",
    );

    let described = fake.stdout_of(&["vendors", "agy"]);

    assert!(
        described.starts_with("vendor=agy installed=yes version=9.8.7 "),
        "{described}"
    );
    assert!(
        described.contains("\neffort: --effort <level> beside a base model id."),
        "{described}"
    );
    assert!(
        described.contains(
            "\nexample config entry: { vendor: agy, model: gemini-4-hydrogen, effort: low, skills: [] }\n"
        ),
        "{described}"
    );
    assert!(
        described.ends_with(
            "models:\ngemini-4-hydrogen efforts=low,high,xhigh\ngemini-pro-orchestrator efforts=none\n"
        ),
        "{described}"
    );
}

#[test]
fn vendors_codex_reads_models_and_efforts_from_the_codex_model_catalog() {
    let fake = Fake::without_vendor();
    fs::write(
        fake.path("codex-home").join("models_cache.json"),
        r#"{"models":[{"slug":"gpt-small","supported_reasoning_levels":[{"effort":"low"},{"effort":"medium"}]},
            {"slug":"gpt-big","supported_reasoning_levels":[{"effort":"high"},{"effort":"ultra"}]}]}"#,
    )
    .expect("write catalog");

    let described = fake.stdout_of(&["vendors", "codex"]);

    assert!(
        described.starts_with("vendor=codex installed=no version=- "),
        "{described}"
    );
    assert!(
        described.ends_with("models:\ngpt-small efforts=low,medium\ngpt-big efforts=high,ultra\n"),
        "{described}"
    );
}

#[test]
fn help_of_run_names_the_event_shapes_and_the_exit_status() {
    let fake = Fake::without_vendor();

    let help = fake.stdout_of(&["run", "--help"]);

    for expected in [
        "--purpose <PURPOSE>",
        "[possible values: claude, codex, agy, cursor, copilot]",
        "[possible values: low, medium, high, xhigh, max]",
        "tool_result  id, output, is_error",
        "Exit status: 0 when the run completed",
    ] {
        assert!(help.contains(expected), "missing `{expected}` in:\n{help}");
    }
}
