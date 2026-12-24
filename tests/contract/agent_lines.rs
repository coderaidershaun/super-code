//! Provides expectations for the CLI lines agents parse, to support automated work
//! so that changes to labels, listings and approval choices are visible.

use super::vendors::{option, tools};
use crate::support::job::{VALIDATION, edit_table, hash_of, project, written};
use crate::support::streams::claude_stream;
use crate::support::{Fake, assert_has, wait_until};

// The host can spend longer than the probe deadline on the first launch
// of a newly written executable. Check the fixture before timing discovery.
fn install_for_probe(fake: &Fake, binary: &str) {
    fake.install(binary);
    let version = std::process::Command::new(fake.path("bin").join(binary))
        .arg("--version")
        .output()
        .expect("start the vendor fixture");
    assert!(version.status.success(), "{version:?}");
    assert_eq!(version.stdout, b"fake-cli 9.8.7 (test)\n");
}

#[test]
fn vendor_list_includes_versions_proofs_and_purposes() {
    let fake = Fake::without_vendor();
    install_for_probe(&fake, "claude");
    install_for_probe(&fake, "cursor-agent");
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
    assert_eq!(fake.stdout_of(&["vendors"]), expected);

    let claude = "claude-haiku-5-5 efforts=low,medium,high,xhigh,max";
    let cursor = "`cursor-agent models` prints the ids";
    for (vendor, model) in [
        ("claude", claude),
        ("copilot", "gpt-6-luna"),
        ("cursor", cursor),
    ] {
        let listed = fake.stdout_of(&["vendors", vendor]);
        assert_has(&listed, &["\nmodels:\n", model]);
    }
    let help = fake.stdout_of(&["run", "--help"]);
    let usage = [
        "--purpose <PURPOSE>",
        "[possible values: claude, codex, agy, cursor, copilot]",
        "[possible values: low, medium, high, xhigh, max]",
        "tool_result  id, output, is_error",
        "Exit status: 0 when the run completed",
    ];
    assert_has(&help, &usage);
}

#[test]
fn vendor_models_group_efforts_and_keep_unknown_catalog_entries() {
    let fake = Fake::without_vendor();
    install_for_probe(&fake, "agy");
    fake.set(
        "models",
        "Fetching available models...\n\
         gemini-4-hydrogen-high\tGemini 4 Hydrogen (High)\n\
         gemini-4-hydrogen-xhigh\tGemini 4 Hydrogen (XHigh)\n\
         gemini-4-hydrogen-low\tGemini 4 Hydrogen (Low)\n\
         gemini-pro-orchestrator\tOrchestrator (Carbon)\n",
    );
    let agy = fake.stdout_of(&["vendors", "agy"]);
    assert!(agy.starts_with("vendor=agy installed=yes version=9.8.7 "));
    let example = "\nexample config entry: { vendor: agy, model: gemini-4-hydrogen, effort: low, skills: [] }\n";
    let effort = "\neffort: --effort <level> beside a base model id.";
    assert_has(&agy, &[effort, example]);
    let models =
        "models:\ngemini-4-hydrogen efforts=low,high,xhigh\ngemini-pro-orchestrator efforts=none\n";
    assert!(agy.ends_with(models), "{agy}");
    let catalog = r#"{"models":[{"slug":"gpt-small","supported_reasoning_levels":[{"effort":"low"},{"effort":"medium"}]},
            {"slug":"gpt-big","supported_reasoning_levels":[{"effort":"high"},{"effort":"ultra"}]}]}"#;
    std::fs::write(fake.path("codex-home/models_cache.json"), catalog).unwrap();
    let codex = fake.stdout_of(&["vendors", "codex"]);
    assert!(codex.starts_with("vendor=codex installed=no version=- "));
    let models = "models:\ngpt-small efforts=low,medium\ngpt-big efforts=high,ultra\n";
    assert!(codex.ends_with(models), "{codex}");
}

#[test]
fn watch_once_lists_only_live_runs_and_a_pipe_defaults_to_once() {
    let fake = tools("claude");
    fake.install("codex");
    fake.write_config("default", super::store::TWO_PURPOSES);
    let run = |purpose, label| ["run", "--purpose", purpose, "--label", label, "x"];
    fake.stdout_of(&run("code-lens", "over already"));
    fake.set("hold", "");
    let mut live = fake.spawn_super_code(&run("code-clean-audit", "auth change"));
    let mut watched = String::new();
    wait_until("watch --once shows the live run", || {
        watched = fake.stdout_of(&["watch", "--once"]);
        watched.contains("status=running")
    });
    fake.release();
    live.wait().expect("reap super-code");
    let start = "purpose=code-clean-audit label=\"auth change\" run=2 status=running \
               vendor=codex model=gpt-5.6-terra effort=xhigh elapsed_s=";
    assert!(watched.starts_with(start), "{watched}");
    assert_eq!(watched.lines().count(), 1);
    let counts = " tokens_input=- tokens_output=- cost_usd=-\n";
    assert!(watched.ends_with(counts), "{watched}");
    assert_eq!(fake.stdout_of(&["watch"]), "");
}

#[test]
fn orchestrators_bound_and_save_one_quoted_label_per_line() {
    let fake = project();
    let answer = |fake: &Fake, labels: &str| {
        let reply = format!(r#"{{"orchestrators":[{labels}]}}"#);
        fake.set("stdout", &claude_stream(&reply));
    };
    let ask = ["orchestrators", "A brief of two features."];
    answer(&fake, r#"{"label":"Billing export"},{"label":"Search"}"#);
    let labels = "label=\"Billing export\"\nlabel=Search\n";
    assert_eq!(fake.stdout_of(&ask), labels);
    let (args, stdin) = fake.call(1);
    let schema = option(&args, "--json-schema");
    assert_has(schema, &[r#""minItems":1"#, r#""maxLength":40"#]);
    assert!(stdin.starts_with("List the orchestrators the work in the brief below needs."));
    assert!(stdin.ends_with("<brief>\nA brief of two features.\n</brief>"));
    answer(&fake, r#"{"label":"One"},{"label":"Two words"}"#);
    let brief = ".super-code/jobs/1/brief.md";
    let from_file = ["orchestrators", "--brief-file", brief];
    let printed = fake.stdout_of(&from_file);
    assert_eq!(printed, "label=One\nlabel=\"Two words\"\n");
    assert_eq!(fake.read_job("orchestrators.txt"), printed);
    assert_eq!(fake.record("2")["job"], "1");
    for labels in [
        "",
        r#"{"label":"12345678901234567890123456789012345678901"}"#,
        r#"{"label":"Search","reason":"big"}"#,
        r#"{"label":"two\nlines"}"#,
    ] {
        let fake = project();
        answer(&fake, labels);
        fake.super_code(&ask).assert().failure().stdout("");
        assert_eq!(fake.calls(), 3, "{labels}");
    }
}

#[test]
fn packets_ready_ends_in_the_action_selected_by_confirmation_policy() {
    let fake = written(VALIDATION);
    let screen = fake.packets("ready");
    let hash = hash_of(&screen);
    assert_eq!(hash.len(), 8);
    let config = fake.work().join(".super-code/config-default.yaml");
    let config = config.display();
    let warning = "A must that cannot be met stops the whole request.";
    let file = format!("   Config file: {config}\n   It was there before this job began.");
    let auto = format!("{warning}
Check the models.
{file}
   Check the vendor, model and effort it gives each role above; if one is wrong, stop the build and edit the file.
The build starts now; no approval is asked (confirm: none in config-orchestration.yaml).
   Watch it: super-code watch
   Stop it: super-code packets stop 1
To start: super-code packets start 1   # hash {hash}
");
    assert!(screen.ends_with(&auto), "{screen}");
    assert!(!screen.contains("Choose one"), "{screen}");
    edit_table(&fake, &[("confirm: none\n", "")]);
    let old = fake.packets("ready");
    let start = "\nTo start: super-code packets start 1   # hash ";
    assert!(old.contains(start) && !old.contains("To confirm:"), "{old}");
    edit_table(&fake, &[("apply: ask", "apply: ask\nconfirm: person")]);
    let screen = fake.packets("ready");
    let hash = hash_of(&screen);
    let manual = format!("{warning}
Before you build, check the models.
{file}
   Check that you are happy with the vendor, model and effort it gives each role above.
Choose one; the first is recommended:
   1. Build it: start the orchestrators above, with these models
   2. Change something: say what, and the lead changes the packets and shows this screen again
   3. Check the models first: edit the config file named above, then the lead shows this screen again
   4. Stop: start nothing; the job folder is kept
To confirm: super-code packets confirm 1 --said \"Build it\" --hash {hash}
");
    assert!(screen.ends_with(&manual), "{screen}");
    fake.write_job("config-created.txt", "x\n");
    let note = "super-code created it when this job started, because there was none, with super-code's default models.\n";
    assert_has(&fake.packets("ready"), &[note]);
}
