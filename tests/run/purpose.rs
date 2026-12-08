//! Tests that a run takes its vendor, model, effort and skills from the config of
//! its purpose, records what chose them, and carries its label into every listing.

use serde_json::{Value, json};

use crate::support::{Fake, events, only, stderr_of};

const TWO_PURPOSES: &str = "\
code-writing: { vendor: claude, model: opus, effort: high }
code-clean-audit: { vendor: codex, model: gpt-5.6-terra, effort: xhigh }
";

/// A project whose default config holds [`TWO_PURPOSES`], with a fake of each
/// of the two vendors.
fn project() -> Fake {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.install("codex");
    fake.write_config("default", TWO_PURPOSES);
    fake
}

fn started(stream: &str) -> Value {
    only(&events(stream), "started").clone()
}

#[test]
fn the_purpose_alone_decides_vendor_model_and_effort() {
    let fake = project();

    let stream = fake.stdout_of(&["run", "--purpose", "code-writing", "x"]);

    let args = fake.args().expect("the vendor was started");
    assert_eq!(&args[5..], ["--model", "opus", "--effort", "high"]);
    let started = started(&stream);
    assert_eq!(started["purpose"], "code-writing");
    assert_eq!(started["config"], "default");
    assert_eq!(started["config_file"], "config-default.yaml");
    assert_eq!(started["vendor"], "claude");
    assert_eq!(started["model"], "opus");
    assert_eq!(started["effort"], "high");
    assert_eq!(started["skills"], json!([]));
    assert_eq!(started.get("overridden"), None);
}

#[test]
fn a_named_config_answers_its_own_purposes_and_the_default_answers_the_rest() {
    let fake = project();
    fake.write_config(
        "cheap",
        "code-writing: { vendor: claude, model: haiku, effort: low }\n",
    );

    let own =
        started(&fake.stdout_of(&["run", "--purpose", "code-writing", "--config", "cheap", "x"]));
    let fallen_back = started(&fake.stdout_of(&[
        "run",
        "--purpose",
        "code-clean-audit",
        "--config",
        "cheap",
        "x",
    ]));

    assert_eq!(own["model"], "haiku");
    assert_eq!(own["config"], "cheap");
    assert_eq!(own["config_file"], "config-cheap.yaml");
    assert_eq!(fallen_back["vendor"], "codex");
    assert_eq!(fallen_back["config"], "cheap");
    assert_eq!(fallen_back["config_file"], "config-default.yaml");
    let record: Value =
        serde_json::from_str(&fake.stdout_of(&["show", "2", "--json"])).expect("json");
    assert_eq!(record["config"], "cheap");
    assert_eq!(record["config_file"], "config-default.yaml");
    assert_eq!(record["purpose"], "code-clean-audit");
}

/// Runs `super-code` with `args`, expects it to fail with `code` before any
/// vendor starts, and returns stderr.
fn refused(fake: &Fake, args: &[&str], code: i32) -> String {
    let assert = fake.super_code(args).assert().failure().code(code);
    assert_eq!(fake.args(), None, "the vendor must not start");
    stderr_of(assert.get_output())
}

#[test]
fn a_purpose_in_no_config_is_refused_with_the_purposes_that_exist() {
    let fake = project();
    fake.write_config(
        "cheap",
        "code-planning: { vendor: claude, model: haiku, effort: low }\n",
    );

    let in_default = refused(&fake, &["run", "--purpose", "code-magic", "x"], 1);
    let in_named = refused(
        &fake,
        &["run", "--purpose", "code-magic", "--config", "cheap", "x"],
        1,
    );

    assert_eq!(
        in_default,
        "error: no purpose `code-magic` in config-default.yaml; the purposes are: \
         code-clean-audit, code-writing\n"
    );
    assert_eq!(
        in_named,
        "error: no purpose `code-magic` in config-cheap.yaml or config-default.yaml; the \
         purposes are: code-clean-audit, code-planning, code-writing\n"
    );
}

#[test]
fn a_run_needs_a_purpose_and_a_config_that_exists() {
    let fake = project();

    let no_purpose = refused(&fake, &["run", "x"], 2);
    let bad_purpose = refused(&fake, &["run", "--purpose", "Code Writing", "x"], 2);
    let no_config = refused(
        &fake,
        &["run", "--purpose", "code-writing", "--config", "fast", "x"],
        1,
    );

    assert!(no_purpose.contains("--purpose <PURPOSE>"), "{no_purpose}");
    assert!(
        bad_purpose.contains("lowercase words joined by hyphens"),
        "{bad_purpose}"
    );
    assert!(
        no_config.starts_with("error: no config named `fast`: "),
        "{no_config}"
    );
    assert!(no_config.ends_with("config-fast.yaml does not exist; the configs are: default\n"));
}

#[test]
fn an_override_replaces_one_field_and_is_recorded_beside_the_configs_value() {
    let fake = project();

    let stream = fake.stdout_of(&[
        "run",
        "--purpose",
        "code-writing",
        "--model",
        "sonnet",
        "--effort",
        "high",
        "x",
    ]);

    let args = fake.args().expect("the vendor was started");
    assert_eq!(&args[5..], ["--model", "sonnet", "--effort", "high"]);
    let started = started(&stream);
    assert_eq!(started["model"], "sonnet");
    // The effort was stated but is the config's own, so it is no override.
    assert_eq!(started["overridden"], json!({"model": "opus"}));
    let record: Value = serde_json::from_str(&fake.stdout_of(&["show", "--json"])).expect("json");
    assert_eq!(record["overridden"], json!({"model": "opus"}));
    let shown = fake.stdout_of(&["show"]);
    assert!(shown.contains(" overridden=model:opus "), "{shown}");
}

#[test]
fn the_label_is_in_the_started_event_and_in_every_listing() {
    let fake = project();

    let stream = fake.stdout_of(&[
        "run",
        "--purpose",
        "code-writing",
        "--label",
        "auth module",
        "x",
    ]);

    assert_eq!(started(&stream)["label"], "auth module");
    let start = "purpose=code-writing label=\"auth module\" run=1 status=completed vendor=claude ";
    assert!(crate::support::listed_runs(&fake).starts_with(start));
    assert!(fake.stdout_of(&["show"]).starts_with(start));
    let record: Value = serde_json::from_str(&fake.stdout_of(&["show", "--json"])).expect("json");
    assert_eq!(record["label"], "auth module");
}

#[test]
fn a_label_longer_than_the_limit_or_of_two_lines_is_refused() {
    let fake = project();
    let exactly_at_limit = "a".repeat(40);
    let too_long = "a".repeat(41);

    fake.stdout_of(&[
        "run",
        "--purpose",
        "code-writing",
        "--label",
        &exactly_at_limit,
        "x",
    ]);
    let long = fake
        .super_code(&[
            "run",
            "--purpose",
            "code-writing",
            "--label",
            &too_long,
            "x",
        ])
        .assert()
        .failure()
        .code(2);
    let two_lines = fake
        .super_code(&[
            "run",
            "--purpose",
            "code-writing",
            "--label",
            "one\ntwo",
            "x",
        ])
        .assert()
        .failure()
        .code(2);

    let long = stderr_of(long.get_output());
    assert!(
        long.contains("a label has at most 40 characters; this one has 41"),
        "{long}"
    );
    let two_lines = stderr_of(two_lines.get_output());
    assert!(
        two_lines.contains("a label is a few words on one line"),
        "{two_lines}"
    );
}

#[test]
fn watch_lists_each_run_in_progress_with_purpose_and_label_first() {
    let fake = project();
    fake.stdout_of(&[
        "run",
        "--purpose",
        "code-writing",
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
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    let mut watched = fake.stdout_of(&["watch", "--once"]);
    while !watched.starts_with(in_progress) {
        assert!(
            std::time::Instant::now() < deadline,
            "watch never showed the run: {watched}"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
        watched = fake.stdout_of(&["watch", "--once"]);
    }

    assert_eq!(
        watched.lines().count(),
        1,
        "only the run in progress: {watched}"
    );
    assert!(
        watched.ends_with(" tokens_input=- tokens_output=- cost_usd=-\n"),
        "{watched}"
    );
    std::fs::remove_file(fake.path("state/hold")).expect("let the vendor end");
    live.wait().expect("reap super-code");
    assert_eq!(
        fake.stdout_of(&["watch"]),
        "",
        "nothing is in progress any more"
    );
}

/// A Claude stream whose agent reads one of the two skill files it was given.
const SKILL_READING_STREAM: &str = r#"{"type":"system","subtype":"init","session_id":"00000000-0000-4000-8000-000000000201","model":"claude-opus-5-5"}
{"type":"assistant","message":{"id":"msg_fixture_01","content":[{"type":"tool_use","id":"toolu_fixture_01","name":"Read","input":{"file_path":"/skills-store/abc123def456/code-tdd/SKILL.md"}}]},"session_id":"00000000-0000-4000-8000-000000000201"}
{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"00000000-0000-4000-8000-000000000201"}
"#;

#[test]
fn skills_are_fetched_through_super_skills_and_named_by_path_before_the_prompt() {
    let fake = project();
    fake.install_super_skills();
    fake.write_config(
        "default",
        "code-writing: { vendor: claude, model: opus, effort: high, skills: [code-essentials, code-tdd] }\n",
    );
    fake.set("stdout", SKILL_READING_STREAM);

    let stream = fake.stdout_of(&["run", "--purpose", "code-writing", "the task itself"]);

    assert_eq!(
        fake.stdin(),
        "Before you start, read each of these skill files in full and follow them:\n\
         - /skills-store/abc123def456/code-essentials/SKILL.md\n\
         - /skills-store/abc123def456/code-tdd/SKILL.md\n\
         A skill names its other files as `<skill>/<file>`; those paths start at \
         /skills-store/abc123def456.\n\
         Your task follows.\n\nthe task itself"
    );
    let started = started(&stream);
    assert_eq!(started["skills"], json!(["code-essentials", "code-tdd"]));
    assert_eq!(started["skills_version"], "sha256:abc123def4567890");
    let record = fake.stdout_of(&["show"]);
    assert!(
        record.contains(
            " skills=code-essentials,code-tdd skills_version=sha256:abc123def4567890 \
             skills_read=code-tdd/SKILL.md\n"
        ),
        "{record} names the one skill file the agent read"
    );
    // One `head` to check the names, then every file of each skill by itself.
    let root = fake.work().display().to_string();
    assert_eq!(
        fake.skills_calls()[1..],
        [
            json!({"root": root, "items": [{"skill": "code-essentials"}]}),
            json!({"root": root, "items": [{"skill": "code-tdd"}]}),
        ]
    );
}

#[test]
fn a_resumed_run_keeps_purpose_label_and_skills_and_sends_no_second_preface() {
    let fake = project();
    fake.install_super_skills();
    fake.write_config(
        "default",
        "code-writing: { vendor: claude, model: opus, effort: high, skills: [code-tdd] }\n",
    );
    fake.stdout_of(&[
        "run",
        "--purpose",
        "code-writing",
        "--label",
        "auth module",
        "first",
    ]);

    let stream = fake.stdout_of(&["run", "--resume", "1", "second"]);

    assert_eq!(fake.stdin(), "second");
    let started = started(&stream);
    assert_eq!(started["purpose"], "code-writing");
    assert_eq!(started["label"], "auth module");
    assert_eq!(started["skills"], json!(["code-tdd"]));
    assert_eq!(started["resumed_from"], 1);
    assert_eq!(fake.skills_calls().len(), 2, "the resume fetched nothing");
}

#[test]
fn an_unknown_skill_or_a_missing_super_skills_halts_before_the_run() {
    let config = "code-writing: { vendor: claude, model: opus, effort: high, skills: [code-tdd, code-magic] }\n";
    let without = project();
    without.write_config("default", config);
    let with = project();
    with.write_config("default", config);
    with.install_super_skills();

    let not_installed = refused(&without, &["run", "--purpose", "code-writing", "x"], 3);
    let unknown = refused(&with, &["run", "--purpose", "code-writing", "x"], 3);

    assert_eq!(
        not_installed,
        "super-code HALT: skill-missing: the skills code-tdd, code-magic need `super-skills`, \
         which is not on PATH; install it or use a purpose with no skills\n"
    );
    assert_eq!(
        unknown,
        "super-code HALT: skill-missing: super-skills does not hold the skill `code-magic`; it \
         holds: code-essentials, code-tdd\n"
    );
    assert_eq!(
        crate::support::listed_runs(&with),
        "",
        "no run may be recorded"
    );
}
