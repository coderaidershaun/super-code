//! Provides tests of CLI-to-CLI delegation, to support mixed-vendor jobs so that
//! checks, resumes and the final commit all use the intended configuration.

use crate::support::job::{CONFIG, VALIDATION, git, merged};
use crate::support::streams::{agy_stream, claude_stream, codex_stream};
use crate::support::{Fake, events, only};
use serde_json::json;
use std::fs;

/// A new child and a continuation both go through the fast prompt check, even if the
/// delegating agent requests no fitting. No decision triggers another decision.
#[test]
fn delegated_prompts_preserve_the_chosen_profile_constraints_and_vendor_on_resume() {
    let fake = Fake::without_vendor();
    for binary in ["codex", "agy", "claude"] {
        fake.install(binary);
    }
    fake.write_config(
        "mixed",
        "system-1: {vendor: codex, model: gpt-6-luna, effort: high}
prompt-improve: {vendor: agy, model: gemini-4-neon, effort: medium}
tier-small: {vendor: claude, model: haiku, effort: low}
",
    );
    fake.write_config(
        "prompt",
        "texts: {check: 'Return the evidence.'}
default:
  base:
    checks:
      goal: [major, Is the outcome unclear?]
vendors:
  claude:
    base: {append: [check]}
",
    );
    fake.set(
        "stdout-1",
        &codex_stream(r#"{"improve":true,"reasons":["goal"]}"#),
    );
    fake.set("stdout-2",&agy_stream(r#"{"prompt":"Make the sort stable. Equal items keep their order.","changes":[],"unresolved":[]}"#));
    fake.set("stdout-3", &claude_stream("done"));
    fake.set(
        "stdout-4",
        &codex_stream(r#"{"improve":true,"reasons":["goal"]}"#),
    );
    fake.set(
        "stdout-5",
        &agy_stream(r#"{"prompt":"Push it.","changes":[],"unresolved":[]}"#),
    );
    fake.set("stdout-6", &claude_stream("done"));
    let worker = |args: &[&str]| {
        let output = fake
            .super_code(args)
            .env("SUPER_CODE_RUN", "42")
            .env("SUPER_CODE_JOB", "3")
            .env("SUPER_CODE_CONFIG", "mixed")
            .assert()
            .success();
        let body = String::from_utf8_lossy(&output.get_output().stdout);
        only(&events(&body), "started").clone()
    };
    let first = worker(&[
        "run",
        "--tier",
        "small",
        "--fit-prompt",
        "none",
        "Make the sort stable.",
    ]);
    assert_eq!(first["run"], 3);
    assert_eq!(first["prompt_fit"]["how"], "improved");
    assert_eq!(fake.record("1")["vendor"], "codex");
    assert_eq!(fake.record("2")["vendor"], "agy");
    assert_eq!(fake.record("3")["vendor"], "claude");
    let prompt = fake.stdin();
    assert!(
        prompt.contains("Equal items keep their order.\n\nReturn the evidence."),
        "{prompt}"
    );
    assert!(prompt.contains("super-code inbox"));
    assert!(fake.environment().contains("SUPER_CODE_CONFIG=mixed"));
    assert!(
        fake.args()
            .expect("arguments")
            .contains(&"Agent,Task".to_owned())
    );
    let second = worker(&["run", "--resume", "3", "Never push."]);
    assert_eq!(second["run"], 6);
    assert_eq!(second["resumed_from"], 3);
    assert_eq!(second["prompt_fit"]["how"], "kept");
    assert!(fake.stdin().contains("Never push."));
    assert_eq!(fake.calls(), 6);
    for id in 1..=6 {
        let record = fake.record(&id.to_string());
        assert_eq!(record["job"], "3");
        assert_eq!(record["config"], "mixed");
        assert_eq!(record["parent"], 42);
    }
}

#[test]
fn the_lead_profile_survives_separate_commands_and_reinitialization_preserves_edits() {
    let fake = Fake::without_vendor();
    fake.install_super_skills();
    // An existing project's customized default is preserved.
    let original = fs::read(fake.config_path("default")).expect("default");
    fake.super_code(&["init", "--profile", "codex-agy"])
        .assert()
        .success();
    assert_eq!(
        fs::read(fake.config_path("default")).expect("config"),
        original
    );
    let profile = fs::read_to_string(fake.config_path("codex-agy")).expect("profile");
    assert!(!profile.contains("vendor: claude"));
    fs::remove_file(fake.config_path("default")).expect("fresh config");
    fake.super_code(&["init", "--profile", "codex-agy"])
        .assert()
        .success();
    assert_eq!(
        fs::read_to_string(fake.config_path("default")).expect("default"),
        profile
    );
    fake.write_config(
        "lean",
        "code-lead: {vendor: codex, model: gpt-6-luna, effort: high, skills: [test-tdd]}
system-1: {vendor: codex, model: gpt-6-luna, effort: medium}
",
    );
    fake.install("codex");
    fake.set(
        "stdout",
        &codex_stream(r#"{"orchestrators":[{"label":"Greeting"}]}"#),
    );
    fake.stdout_of(&[
        "start",
        "--vendor",
        "codex",
        "--config",
        "lean",
        "Print a greeting.",
    ]);
    let folder = fake.project_file(".super-code/jobs/1");
    let lead: serde_json::Value =
        serde_json::from_slice(&fs::read(folder.join("lead.json")).expect("lead")).expect("json");
    assert_eq!(lead["skills"], json!(["test-tdd"]));
    fs::write(folder.join("brief.md"), "Print a greeting.").expect("brief");
    fake.stdout_of(&[
        "orchestrators",
        "--brief-file",
        ".super-code/jobs/1/brief.md",
    ]);
    assert_eq!(fake.record("1")["config"], "lean");
    fake.stdout_of(&["packets", "new", "1"]);
    fs::write(folder.join("o1/job.md"), "Write out.txt").expect("task");
    fs::write(folder.join("o1/validation.yaml"), VALIDATION).expect("checks");
    fake.stdout_of(&["packets", "ready", "1"]);
    assert_eq!(
        fs::read_to_string(folder.join("config-name.txt"))
            .expect("file")
            .trim(),
        "lean"
    );
}

#[test]
fn commit_skills_are_given_inline_in_config_order_and_cannot_replace_recorded_validation() {
    let fake = merged(VALIDATION, &[]);
    fake.write_config("default", &format!("{CONFIG}git-commit: {{ vendor: claude, model: haiku, effort: medium, skills: [git-commit, style] }}\n"));
    fake.install("super-skills");
    fs::write(
        fake.path("bin/super-skills"),
        r#"#!/bin/sh
cat >/dev/null
case "$2" in
head) echo '{"names":["git-commit","style"]}' ;;
describe) echo '{"skills":[{"files":[],"links":[]}]}' ;;
ingest)
  mkdir -p "$FAKE_STATE/git-commit" "$FAKE_STATE/style"
  echo 'Use a short imperative.' > "$FAKE_STATE/git-commit/SKILL.md"
  echo 'Avoid jargon.' > "$FAKE_STATE/style/SKILL.md"
  printf '{"dir":"%s","version":"test"}\n' "$FAKE_STATE"
  ;;
esac
"#,
    )
    .expect("skill fixture");
    fake.set(
        "stdout",
        &claude_stream(r#"{"subject":"Write a short greeting"}"#),
    );
    let report = fake.stdout_of(&["packets", "verify", "1"]);
    assert!(report.contains("Subject by git-commit run"), "{report}");
    let sessions = events(&fake.stdout_of(&["sessions", "1"]));
    let calls: Vec<_> = sessions
        .iter()
        .filter(|s| s["purpose"] == "git-commit")
        .collect();
    assert_eq!(calls.len(), 1);
    let record = fake.record(&calls[0]["run"].to_string());
    assert_eq!(record["skills"], json!(["git-commit", "style"]));
    let prompt = record["prompt"].as_str().expect("prompt");
    assert!(
        prompt.find("Use a short imperative.").expect("first")
            < prompt.find("Avoid jargon.").expect("second")
    );
    assert!(prompt.contains("out.txt"));
    let log = git(&fake, &["log", "--all", "--format=%B"]);
    assert!(
        log.contains("Write a short greeting\n\nValidated by super-code, job 1"),
        "{log}"
    );
}

/// A caller cannot turn a broken prompt checker into an unchecked worker launch.
#[test]
fn a_failed_classifier_refuses_the_delegation_before_starting_the_worker() {
    let fake = Fake::without_vendor();
    fake.install("agy");
    fake.write_config(
        "mixed",
        "system-1: {vendor: codex, model: gpt-6-luna, effort: high}
tier-standard: {vendor: agy, model: gemini-4-hydrogen, effort: medium}
",
    );
    fake.write_config(
        "prompt",
        "texts: {}
default:
  base:
    checks:
      goal: [major, Is the outcome unclear?]
vendors: {}
",
    );
    let result = fake
        .super_code(&[
            "run",
            "--tier",
            "standard",
            "--fit-prompt",
            "none",
            "Count words.",
        ])
        .env("SUPER_CODE_RUN", "42")
        .env("SUPER_CODE_JOB", "3")
        .env("SUPER_CODE_CONFIG", "mixed")
        .assert()
        .failure();
    let message = String::from_utf8_lossy(&result.get_output().stderr);
    assert!(
        message.contains("No worker was launched") && message.contains("codex"),
        "{message}"
    );
    assert_eq!(fake.calls(), 0, "the available worker was never called");
}
