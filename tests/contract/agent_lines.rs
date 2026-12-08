//! Provides the contract of the lines an agent reads and acts on — the vendor list,
//! `watch --once`, the labels of `orchestrators` and the last lines of the screen of
//! `packets ready` — to support agents that parse super-code's output so that a line
//! whose form moves fails here before an agent misreads it.

use std::fs;

use serde_json::json;

use crate::support::job::{VALIDATION, edit_table, hash_of, project, written};
use crate::support::streams::claude_stream;
use crate::support::{Fake, wait_until};

#[test]
fn the_vendor_list_and_the_help_tell_an_agent_how_to_run_each_vendor() {
    let fake = Fake::without_vendor();
    fake.install("claude");
    fake.install("cursor-agent");
    assert_eq!(
        fake.stdout_of(&["vendors"]),
        "\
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
",
        "the vendor list"
    );

    // Antigravity's own model list, folded into base models with their efforts.
    fake.install("agy");
    fake.set(
        "models",
        "Fetching available models...\n\
         gemini-4-hydrogen-high\tGemini 4 Hydrogen (High)\n\
         gemini-4-hydrogen-xhigh\tGemini 4 Hydrogen (XHigh)\n\
         gemini-4-hydrogen-low\tGemini 4 Hydrogen (Low)\n\
         gemini-pro-orchestrator\tOrchestrator (Carbon)\n",
    );
    let agy = fake.stdout_of(&["vendors", "agy"]);
    assert!(
        agy.starts_with("vendor=agy installed=yes version=9.8.7 ")
            && agy.contains("\neffort: --effort <level> beside a base model id.")
            && agy.contains(
                "\nexample config entry: { vendor: agy, model: gemini-4-hydrogen, effort: low, skills: [] }\n"
            )
            && agy.ends_with(
                "models:\ngemini-4-hydrogen efforts=low,high,xhigh\ngemini-pro-orchestrator efforts=none\n"
            ),
        "vendors agy:\n{agy}"
    );

    // Codex's models and efforts, from its model catalog.
    fs::write(
        fake.path("codex-home").join("models_cache.json"),
        r#"{"models":[{"slug":"gpt-small","supported_reasoning_levels":[{"effort":"low"},{"effort":"medium"}]},
            {"slug":"gpt-big","supported_reasoning_levels":[{"effort":"high"},{"effort":"ultra"}]}]}"#,
    )
    .expect("write catalog");
    let codex = fake.stdout_of(&["vendors", "codex"]);
    assert!(
        codex.starts_with("vendor=codex installed=no version=- ")
            && codex
                .ends_with("models:\ngpt-small efforts=low,medium\ngpt-big efforts=high,ultra\n"),
        "vendors codex:\n{codex}"
    );

    let help = fake.stdout_of(&["run", "--help"]);
    for expected in [
        "--purpose <PURPOSE>",
        "[possible values: claude, codex, agy, cursor, copilot]",
        "[possible values: low, medium, high, xhigh, max]",
        "tool_result  id, output, is_error",
        "Exit status: 0 when the run completed",
    ] {
        assert!(
            help.contains(expected),
            "run --help lacks `{expected}`:\n{help}"
        );
    }
}

#[test]
fn watch_once_and_the_labels_of_orchestrators_are_one_line_each() {
    // `watch --once`: one line for each run in progress, purpose and label first.
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.install("codex");
    fake.write_config(
        "default",
        "code-lens: { vendor: claude, model: opus, effort: high }\n\
         code-clean-audit: { vendor: codex, model: gpt-5.6-terra, effort: xhigh }\n",
    );
    fake.stdout_of(&[
        "run",
        "--purpose",
        "code-lens",
        "--label",
        "over already",
        "x",
    ]);
    fake.set("hold", "");
    let mut live = fake.spawn_super_code(&[
        "run",
        "--purpose",
        "code-clean-audit",
        "--label",
        "auth change",
        "x",
    ]);
    let in_progress = "purpose=code-clean-audit label=\"auth change\" run=2 status=running \
                       vendor=codex model=gpt-5.6-terra effort=xhigh elapsed_s=";
    let mut watched = String::new();
    wait_until("watch --once shows the run in progress", || {
        watched = fake.stdout_of(&["watch", "--once"]);
        watched.starts_with(in_progress)
    });
    fake.release();
    live.wait().expect("reap super-code");
    assert_eq!(
        watched.lines().count(),
        1,
        "only the run in progress: {watched}"
    );
    assert!(
        watched.ends_with(" tokens_input=- tokens_output=- cost_usd=-\n"),
        "the line ends with the counts: {watched}"
    );
    assert_eq!(
        fake.stdout_of(&["watch"]),
        "",
        "nothing is in progress any more"
    );

    // `orchestrators`: one label per line, from a schema that bounds them.
    let fake = project();
    fake.set(
        "stdout",
        &claude_stream(
            &json!({"orchestrators": [{"label": "Billing export"}, {"label": "Search"}]})
                .to_string(),
        ),
    );
    assert_eq!(
        fake.stdout_of(&["orchestrators", "A brief of two features."]),
        "label=\"Billing export\"\nlabel=Search\n",
        "one label per line"
    );
    let (args, stdin) = fake.call(1);
    let schema = &args[args
        .iter()
        .position(|arg| arg == "--json-schema")
        .expect("schema")
        + 1];
    assert!(
        schema.contains(r#""minItems":1"#) && schema.contains(r#""maxLength":40"#),
        "the schema bounds the list and each label: {schema}"
    );
    assert!(
        stdin.starts_with("List the orchestrators the work in the brief below needs.")
            && stdin.ends_with("<brief>\nA brief of two features.\n</brief>"),
        "the question holds the brief: {stdin}"
    );
    // Beside a brief in a job folder, the list is saved and the decision is the job's.
    fake.set(
        "stdout",
        &claude_stream(r#"{"orchestrators":[{"label":"One"},{"label":"Two words"}]}"#),
    );
    let brief = fake.project_file(".super-code/jobs/1/brief.md");
    let printed = fake.stdout_of(&[
        "orchestrators",
        "--brief-file",
        brief.to_str().expect("utf8"),
    ]);
    let saved = fs::read_to_string(fake.project_file(".super-code/jobs/1/orchestrators.txt"))
        .expect("saved");
    assert_eq!(
        (printed.as_str(), saved.as_str()),
        (
            "label=One\nlabel=\"Two words\"\n",
            "label=One\nlabel=\"Two words\"\n"
        ),
        "the list printed and saved beside the brief"
    );
    assert_eq!(
        fake.record("2")["job"],
        "1",
        "the decision shows under its job"
    );

    // An empty list, a long label, extra fields or two lines are asked again, then refused.
    for answer in [
        json!({"orchestrators": []}),
        json!({"orchestrators": [{"label": "x".repeat(41)}]}),
        json!({"orchestrators": [{"label": "Search", "reason": "big"}]}),
        json!({"orchestrators": [{"label": "two\nlines"}]}),
    ] {
        let fake = project();
        fake.set("stdout", &claude_stream(&answer.to_string()));
        let output = fake
            .super_code(&["orchestrators", "A brief of two features."])
            .output()
            .expect("orchestrators");
        assert!(
            !output.status.success() && output.stdout.is_empty(),
            "refused: {answer}"
        );
        assert_eq!(fake.calls(), 3, "asked again twice: {answer}");
    }
}

#[test]
fn the_screen_of_a_ready_job_ends_with_the_config_to_check_and_the_line_to_run() {
    // With no approval asked: the config to check, how to watch and stop, and `To start:`.
    let fake = written(VALIDATION);
    let screen = fake.stdout_of(&["packets", "ready", "1"]);
    let config = screen
        .lines()
        .find_map(|line| line.strip_prefix("   Config file: "))
        .expect("the config is named")
        .to_owned();
    assert!(
        config.starts_with('/') && config.ends_with("/work/.super-code/config-default.yaml"),
        "the config's real path: {config}"
    );
    let hash = hash_of(&screen);
    assert_eq!(hash.len(), 8, "the hash: {hash}");
    assert!(
        screen.ends_with(&format!(
            "A must that cannot be met stops the whole request.\n\
             Check the models.\n   \
             Config file: {config}\n   \
             It was there before this job began.\n   \
             Check the vendor, model and effort it gives each role above; if one is wrong, stop the build and edit the file.\n\
             The build starts now; no approval is asked (confirm: none in config-orchestration.yaml).\n   \
             Watch it: super-code watch\n   \
             Stop it: super-code packets stop 1\n\
             To start: super-code packets start 1   # hash {hash}\n"
        )) && !screen.contains("Choose one"),
        "the end of the screen with no approval:\n{screen}"
    );

    // A table written before the setting asks no one.
    edit_table(&fake, &[("confirm: none\n", "")]);
    let old = fake.stdout_of(&["packets", "ready", "1"]);
    assert!(
        old.contains("\nTo start: super-code packets start 1   # hash ")
            && !old.contains("To confirm:"),
        "a table without the setting:\n{old}"
    );

    // With the person asked: the choice whose first option builds, and `To confirm:`.
    let fake = written(VALIDATION);
    edit_table(&fake, &[("confirm: none", "confirm: person")]);
    let screen = fake.stdout_of(&["packets", "ready", "1"]);
    let hash = hash_of(&screen);
    let config = screen
        .lines()
        .find_map(|line| line.strip_prefix("   Config file: "))
        .expect("the config is named")
        .to_owned();
    assert!(
        screen.ends_with(&format!(
            "A must that cannot be met stops the whole request.\n\
             Before you build, check the models.\n   \
             Config file: {config}\n   \
             It was there before this job began.\n   \
             Check that you are happy with the vendor, model and effort it gives each role above.\n\
             Choose one; the first is recommended:\n   \
             1. Build it: start the orchestrators above, with these models\n   \
             2. Change something: say what, and the lead changes the packets and shows this screen again\n   \
             3. Check the models first: edit the config file named above, then the lead shows this screen again\n   \
             4. Stop: start nothing; the job folder is kept\n\
             To confirm: super-code packets confirm 1 --said \"Build it\" --hash {hash}\n"
        )),
        "the end of the screen that asks the person:\n{screen}"
    );
    // A config that super-code start wrote for this job is named as new.
    fs::write(
        fake.project_file(".super-code/jobs/1/config-created.txt"),
        "x\n",
    )
    .expect("note");
    let again = fake.stdout_of(&["packets", "ready", "1"]);
    assert!(
        again.contains(
            "super-code created it when this job started, because there was none, with super-code's default models.\n"
        ),
        "a config this job created:\n{again}"
    );
}
