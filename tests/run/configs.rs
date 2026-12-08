//! Tests of the config files themselves: the default that always exists, strict
//! reading, and the `super-code config` commands that list, resolve and check them.

use std::fs;

use crate::support::{Fake, stderr_of};

/// A project with no config file at all.
fn bare_project() -> Fake {
    let fake = Fake::without_vendor();
    fs::remove_file(fake.config_path("default")).expect("remove the test config");
    fake
}

#[test]
fn a_command_that_needs_the_default_writes_it_first_and_says_so() {
    let fake = bare_project();

    let assert = fake.super_code(&["config", "list"]).assert().success();

    let output = assert.get_output();
    let note = stderr_of(output);
    assert!(note.starts_with("note: wrote "), "{note}");
    assert!(
        note.ends_with("config-default.yaml, the default config; edit it to choose the agents\n")
    );
    let listed = String::from_utf8(output.stdout.clone()).expect("utf8 stdout");
    let purposes: Vec<&str> = listed
        .lines()
        .map(|line| line.split(' ').nth(1).expect("a purpose field"))
        .collect();
    assert_eq!(
        purposes,
        [
            "purpose=code-clean-architecture",
            "purpose=code-clean-audit",
            "purpose=code-clean-commenting",
            "purpose=code-clean-ergonomics",
            "purpose=code-clean-prune",
            "purpose=code-clean-small",
            "purpose=code-clean-tests",
            "purpose=code-lead",
            "purpose=code-orchestration",
            "purpose=code-planning",
            "purpose=code-validation-bdd",
            "purpose=code-validation-tests",
            "purpose=code-writing",
            "purpose=prompt-improve",
            "purpose=system-1",
            "purpose=tier-frontier",
            "purpose=tier-small",
            "purpose=tier-standard",
            "purpose=tier-strong",
        ]
    );
    assert!(
        listed.contains(
            "config=default purpose=code-clean-prune vendor=claude model=opus effort=medium \
             skills=code-smells\n"
        ),
        "{listed}"
    );
    // The folder keeps its configs in Git and nothing else.
    assert_eq!(
        fs::read_to_string(fake.work().join(".super-code/.gitignore")).expect("gitignore"),
        "*\n!.gitignore\n!config-*.yaml\n!policy.md\n"
    );
}

/// Writes `yaml` as the default config and returns the error of reading it.
fn reading_error(yaml: &str) -> String {
    let fake = Fake::without_vendor();
    fake.install("claude");
    fake.write_config("default", yaml);
    let assert = fake
        .super_code(&["run", "--purpose", "code-writing", "x"])
        .assert()
        .failure()
        .code(1);
    assert_eq!(fake.args(), None, "the vendor must not start");
    stderr_of(assert.get_output())
}

#[test]
fn a_config_with_an_unknown_key_vendor_or_effort_is_refused() {
    let unknown_key = reading_error(
        "code-writing: { vendor: claude, model: opus, effort: high, temperature: 1 }\n",
    );
    let unknown_vendor =
        reading_error("code-writing: { vendor: gemini, model: x, effort: high }\n");
    let unknown_effort =
        reading_error("code-writing: { vendor: claude, model: opus, effort: ultra }\n");
    let missing_model = reading_error("code-writing: { vendor: claude, effort: high }\n");

    assert!(
        unknown_key.contains("config-default.yaml is not a valid config"),
        "{unknown_key}"
    );
    assert!(
        unknown_key.contains("unknown field `temperature`"),
        "{unknown_key}"
    );
    assert!(
        unknown_vendor.contains("unknown variant `gemini`, expected one of `claude`, `codex`, `agy`, `cursor`, `copilot`"),
        "{unknown_vendor}"
    );
    assert!(
        unknown_effort.contains(
            "unknown variant `ultra`, expected one of `low`, `medium`, `high`, `xhigh`, `max`"
        ),
        "{unknown_effort}"
    );
    assert!(
        missing_model.contains("missing field `model`"),
        "{missing_model}"
    );
}

#[test]
fn a_config_whose_effort_the_vendor_cannot_run_exactly_is_refused_by_the_runners_rule() {
    let lowered = reading_error(
        "code-writing: { vendor: claude, model: claude-sonnet-4-6, effort: xhigh }\n",
    );
    let unnamed =
        reading_error("code-writing: { vendor: cursor, model: composer-2.5, effort: high }\n");
    let bad_name = reading_error("Code_Writing: { vendor: claude, model: opus, effort: high }\n");

    assert!(
        lowered.ends_with(
            "config-default.yaml, purpose code-writing: claude cannot run model claude-sonnet-4-6 \
             at effort xhigh; it accepts low, medium, high, max for that model; pass \
             --allow-inexact to run anyway\n"
        ),
        "{lowered}"
    );
    assert!(
        unnamed.contains("which names no effort, at effort high"),
        "{unnamed}"
    );
    assert!(
        bad_name.contains(
            "names the purpose `Code_Writing`; a purpose is lowercase words joined by hyphens"
        ),
        "{bad_name}"
    );
}

/// An orchestration table whose every role is code-writing.
const ONE_ROLE_TABLE: &str = "\
questions: { hard: Is it hard? }
step_up: { when_any: [hard] }
roles: { freehand: { worker: { purpose: code-writing } } }
loop: { step_up_after: 2, block_after: 4, max_rounds: 8, on_block: request }
clean: { small_below: 50, small: code-writing, lenses: [], lens_timeout_s: 60 }
";

#[test]
fn config_check_reports_a_table_that_names_a_missing_purpose_and_a_policy_naming_no_command() {
    let fake = Fake::without_vendor();
    fake.install_super_skills();
    fake.write_config(
        "default",
        "code-writing: { vendor: claude, model: opus, effort: high }\n",
    );
    fake.write_config(
        "orchestration",
        &ONE_ROLE_TABLE.replace("small: code-writing", "small: code-nothing"),
    );
    fs::write(
        fake.work().join(".super-code/policy.md"),
        "Start agents with `super-code run`, and judge with `super-code judge`.\n",
    )
    .expect("a policy");

    let assert = fake.super_code(&["config", "check"]).assert().code(1);

    let errors = stderr_of(assert.get_output());
    assert!(
        errors.contains("invalid config-orchestration.yaml: clean.small names `code-nothing`, which no config holds"),
        "{errors}"
    );
    assert!(
        errors.contains("invalid policy.md: it names `super-code judge`, which is no command"),
        "{errors}"
    );
}

#[test]
fn config_check_reports_each_file_and_fails_when_one_is_invalid() {
    let fake = Fake::without_vendor();
    fake.install_super_skills();
    fake.write_config(
        "default",
        "code-writing: { vendor: claude, model: opus, effort: high, skills: [code-tdd] }\n",
    );
    fake.write_config(
        "cheap",
        "code-writing: { vendor: claude, model: haiku, effort: low }\n",
    );
    fake.write_config("orchestration", ONE_ROLE_TABLE);

    let valid = fake.stdout_of(&["config", "check"]);
    fake.write_config(
        "cheap",
        "code-writing: { vendor: claude, model: haiku, effort: low, skills: [code-magic] }\n",
    );
    fake.write_config("wrong", "code-writing: { vendor: claude, model: haiku }\n");
    let assert = fake
        .super_code(&["config", "check"])
        .assert()
        .failure()
        .code(1);

    assert_eq!(
        valid,
        "ok config-orchestration.yaml\nok policy.md\nok config-cheap.yaml purposes=1\nok config-default.yaml purposes=1\n"
    );
    let output = assert.get_output();
    assert_eq!(
        String::from_utf8(output.stdout.clone()).expect("utf8 stdout"),
        "ok config-orchestration.yaml\nok policy.md\nok config-default.yaml purposes=1\n"
    );
    let errors = stderr_of(output);
    // The table is one written before the policy chose the pattern.
    assert!(
        errors.contains("note: config-orchestration.yaml still has questions, step_up, roles, which policy.md now decides; they are ignored\n"),
        "{errors}"
    );
    assert!(
        errors.contains(
            "invalid config-cheap.yaml: super-skills does not hold the skill `code-magic`"
        ),
        "{errors}"
    );
    assert!(errors.contains("invalid config-wrong.yaml: "), "{errors}");
    assert!(errors.contains("missing field `effort`"), "{errors}");
    assert!(
        errors.ends_with("error: 2 config file(s) are invalid\n"),
        "{errors}"
    );
}

#[test]
fn every_command_finds_the_project_from_a_subfolder_and_a_nested_project_keeps_its_own() {
    let fake = Fake::without_vendor();
    let made = crate::support::test_git()
        .args(["init", "-q"])
        .current_dir(fake.work())
        .status()
        .expect("git");
    assert!(made.success());
    let deep = fake.work().join("src/deep");
    fs::create_dir_all(&deep).expect("a subfolder");
    let in_folder = |folder: &std::path::Path, args: &[&str]| {
        let output = fake
            .super_code(args)
            .current_dir(folder)
            .env_remove("SUPER_CODE_STORE")
            .assert()
            .success();
        String::from_utf8(output.get_output().stdout.clone()).expect("utf8")
    };

    fake.super_code(&["halt", "raise", "test-halt", "raised at the top"])
        .env_remove("SUPER_CODE_STORE")
        .assert()
        .code(3);
    let seen = in_folder(&deep, &["halt", "show"]);
    let listed = in_folder(&deep, &["config", "list"]);

    assert!(seen.contains("test-halt"), "the store of the top: {seen}");
    assert!(listed.contains("purpose="), "{listed}");
    assert!(
        !deep.join(".super-code").exists(),
        "nothing new in the subfolder"
    );
    assert!(!fake.work().join("src/.super-code").exists());

    let inner = fake.work().join("inner");
    fs::create_dir_all(inner.join(".super-code")).expect("a nested project");
    fs::create_dir_all(inner.join("x")).expect("its subfolder");
    in_folder(&inner.join("x"), &["config", "list"]);
    assert!(
        inner.join(".super-code/config-default.yaml").is_file(),
        "the nested project's own folder wins over the outer repository's top"
    );
}
