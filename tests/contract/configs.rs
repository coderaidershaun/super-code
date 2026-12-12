//! Provides the contract of the config files a person edits — the purpose configs,
//! the orchestration table and the prompt notes — to support configs that are read
//! strictly so that a file super-code would misread is refused here with its fault.

use std::fs;

use serde_json::json;

use crate::support::{Fake, events, only, stderr_of};

/// A project with no config file at all.
fn bare_project() -> Fake {
    let fake = Fake::without_vendor();
    fs::remove_file(fake.config_path("default")).expect("remove the test config");
    fake
}

#[test]
fn the_mixed_profile_covers_every_route_without_spending_claude_credits() {
    use super_code::config::{CHALLENGER, Configs, built_in_purposes};
    use super_code::vendors::VendorName::{Agy, Codex};

    let fake = bare_project();
    fake.install_super_skills();
    fake.write_config("codex-agy", include_str!("../../src/config/codex-agy.yaml"));
    fake.stdout_of(&["config", "check"]);
    let configs = Configs::of(&fake.work());
    for (purpose, default) in built_in_purposes() {
        let resolved = configs.resolve("codex-agy", &purpose).expect("purpose");
        assert_eq!(resolved.file, "config-codex-agy.yaml", "{purpose}");
        assert!(matches!(resolved.agent.vendor, Codex | Agy), "{purpose}");
        assert_eq!(resolved.agent.skills, default.skills, "{purpose}");
    }
    let tier = |name| configs.resolve_tier("codex-agy", name).expect("tier").agent;
    assert_eq!(tier("frontier").vendor, Codex);
    assert_eq!(tier(CHALLENGER).vendor, Agy);
}

/// The error of a run of purpose `code-lens` when `yaml` is the default config.
fn reading_error(yaml: &str) -> String {
    let fake = Fake::without_vendor();
    fake.install("claude");
    fake.write_config("default", yaml);
    let error = fake.refused(&["run", "--purpose", "code-lens", "x"], 1);
    assert_eq!(fake.args(), None, "the vendor must not start: {yaml}");
    error
}

/// An orchestration table written before the policy and the concerns.
const ONE_ROLE_TABLE: &str = "\
questions: { hard: Is it hard? }
step_up: { when_any: [hard] }
roles: { freehand: { worker: { purpose: code-lens } } }
loop: { step_up_after: 2, block_after: 4, max_rounds: 8, on_block: request }
clean: { small_below: 50, small: code-lens, lenses: [], lens_timeout_s: 60 }
";

#[test]
fn a_purpose_config_is_written_once_read_strictly_and_checked_whole() {
    // The default is written once, by the first command that needs it, and an
    // edit is never overwritten.
    let fake = bare_project();
    let path = fake.work().join(".super-code/config-default.yaml");
    fake.super_code(&["config", "list"])
        .output()
        .expect("config list");
    let written = fs::read_to_string(&path).expect("the default config");
    assert!(
        written.starts_with("# Which agent does each kind of work")
            && written.contains("copy this file to `config-<name>.yaml`"),
        "the default config says how to use it:\n{written}"
    );
    fs::write(
        &path,
        "code-lens: { vendor: claude, model: haiku, effort: low }\n",
    )
    .expect("edit");
    let again = fake
        .super_code(&["config", "list"])
        .output()
        .expect("config list");
    assert!(
        !stderr_of(&again).contains("wrote"),
        "an edited config is not written again"
    );
    assert_eq!(
        fs::read_to_string(&path).expect("the edited config"),
        "code-lens: { vendor: claude, model: haiku, effort: low }\n",
        "an edited config is never overwritten"
    );

    // A command that needs the default writes it first and says so.
    let fake = bare_project();
    let output = fake
        .super_code(&["config", "list"])
        .output()
        .expect("config list");
    let note = stderr_of(&output);
    assert!(
        note.starts_with("note: wrote ")
            && note.ends_with(
                "config-default.yaml, the default config; edit it to choose the agents\n"
            ),
        "the note of a written default: {note}"
    );
    let listed = String::from_utf8_lossy(&output.stdout).into_owned();
    let purposes: Vec<&str> = listed
        .lines()
        .map(|line| line.split(' ').nth(1).expect("a purpose field"))
        .collect();
    assert_eq!(
        purposes,
        [
            "purpose=code-clean-orchestration",
            "purpose=code-lead",
            "purpose=code-orchestration",
            "purpose=git-commit",
            "purpose=prompt-improve",
            "purpose=system-1",
            "purpose=tier-frontier",
            "purpose=tier-small",
            "purpose=tier-standard",
            "purpose=tier-strong",
        ],
        "the purposes of the default config"
    );
    assert!(
        listed.contains(
            "config=default purpose=tier-strong vendor=claude model=opus effort=medium \
             skills=-\n"
        ),
        "a listed purpose:\n{listed}"
    );

    // Strict reading: an unknown key, vendor or effort, or a missing field.
    let unknown_key =
        reading_error("code-lens: { vendor: claude, model: opus, effort: high, temperature: 1 }\n");
    assert!(
        unknown_key.contains("config-default.yaml is not a valid config")
            && unknown_key.contains("unknown field `temperature`"),
        "an unknown key: {unknown_key}"
    );
    let unknown_vendor = reading_error("code-lens: { vendor: gemini, model: x, effort: high }\n");
    assert!(
        unknown_vendor.contains(
            "unknown variant `gemini`, expected one of `claude`, `codex`, `agy`, `cursor`, `copilot`"
        ),
        "an unknown vendor: {unknown_vendor}"
    );
    let unknown_effort =
        reading_error("code-lens: { vendor: claude, model: opus, effort: ultra }\n");
    assert!(
        unknown_effort.contains(
            "unknown variant `ultra`, expected one of `low`, `medium`, `high`, `xhigh`, `max`"
        ),
        "an unknown effort: {unknown_effort}"
    );
    let missing_model = reading_error("code-lens: { vendor: claude, effort: high }\n");
    assert!(
        missing_model.contains("missing field `model`"),
        "a missing model: {missing_model}"
    );

    // The runner's rule of each vendor, and the form of a purpose's name.
    let lowered =
        reading_error("code-lens: { vendor: claude, model: claude-sonnet-4-6, effort: xhigh }\n");
    assert!(
        lowered.ends_with(
            "config-default.yaml, purpose code-lens: claude cannot run model claude-sonnet-4-6 \
             at effort xhigh; it accepts low, medium, high, max for that model; pass \
             --allow-inexact to run anyway\n"
        ),
        "an effort the model would lower: {lowered}"
    );
    let unnamed =
        reading_error("code-lens: { vendor: cursor, model: composer-2.5, effort: high }\n");
    assert!(
        unnamed.contains("which names no effort, at effort high"),
        "cursor's rule: {unnamed}"
    );
    let bad_name = reading_error("Code_Lens: { vendor: claude, model: opus, effort: high }\n");
    assert!(
        bad_name.contains(
            "names the purpose `Code_Lens`; a purpose is lowercase words joined by hyphens"
        ),
        "a purpose's name: {bad_name}"
    );

    // A purpose or config that does not exist, and a run with none.
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.write_config("default", "code-lens: { vendor: claude, model: opus, effort: high }\ncode-clean-audit: { vendor: claude, model: opus, effort: high }\n");
    fake.write_config(
        "cheap",
        "code-plan: { vendor: claude, model: haiku, effort: low }\n",
    );
    assert_eq!(
        fake.refused(&["run", "--purpose", "code-magic", "x"], 1),
        "error: no purpose `code-magic` in config-default.yaml; the purposes are: \
         code-clean-audit, code-lens\n",
        "a purpose in no config"
    );
    assert_eq!(
        fake.refused(
            &["run", "--purpose", "code-magic", "--config", "cheap", "x"],
            1
        ),
        "error: no purpose `code-magic` in config-cheap.yaml or config-default.yaml; the \
         purposes are: code-clean-audit, code-lens, code-plan\n",
        "a purpose in neither the named config nor the default"
    );
    let no_purpose = fake.refused(&["run", "x"], 2);
    assert!(
        no_purpose.contains("--purpose <PURPOSE>"),
        "a run with no purpose: {no_purpose}"
    );
    let bad_purpose = fake.refused(&["run", "--purpose", "Code Lens", "x"], 2);
    assert!(
        bad_purpose.contains("lowercase words joined by hyphens"),
        "{bad_purpose}"
    );
    let no_config = fake.refused(
        &["run", "--purpose", "code-lens", "--config", "fast", "x"],
        1,
    );
    assert!(
        no_config.starts_with("error: no config named `fast`: ")
            && no_config
                .ends_with("config-fast.yaml does not exist; the configs are: cheap, default\n"),
        "a config that does not exist: {no_config}"
    );
    assert_eq!(fake.args(), None, "no refused run starts the vendor");

    // `config check` reports each file and fails when one is invalid.
    let fake = Fake::without_vendor();
    fake.install_super_skills();
    fake.write_config(
        "default",
        "code-lens: { vendor: claude, model: opus, effort: high, skills: [test-tdd] }\n",
    );
    fake.write_config(
        "cheap",
        "code-lens: { vendor: claude, model: haiku, effort: low }\n",
    );
    fake.write_config("orchestration", ONE_ROLE_TABLE);
    assert_eq!(
        fake.stdout_of(&["config", "check"]),
        "ok config-orchestration.yaml\nok policy.md\nok config-cheap.yaml purposes=1\nok config-default.yaml purposes=1\n",
        "config check of valid files"
    );
    fake.write_config(
        "cheap",
        "code-lens: { vendor: claude, model: haiku, effort: low, skills: [code-magic] }\n",
    );
    fake.write_config("wrong", "code-lens: { vendor: claude, model: haiku }\n");
    let output = fake
        .super_code(&["config", "check"])
        .output()
        .expect("config check");
    assert_eq!(
        output.status.code(),
        Some(1),
        "config check of invalid files"
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "ok config-orchestration.yaml\nok policy.md\nok config-default.yaml purposes=1\n",
        "config check names only the valid files on stdout"
    );
    let errors = stderr_of(&output);
    assert!(
        errors.contains(
            "invalid config-cheap.yaml: super-skills does not hold the skill `code-magic`"
        ) && errors.contains("invalid config-wrong.yaml: ")
            && errors.contains("missing field `effort`")
            && errors.contains(
                "note: config-orchestration.yaml still has questions, step_up, roles, \
                 loop.step_up_after, clean.small_below, clean.small, clean.lenses, clean.lens_timeout_s, which \
                 policy.md and clean.concerns now decide; they are ignored\n"
            )
            && errors.ends_with("error: 2 config file(s) are invalid\n"),
        "config check names each invalid file: {errors}"
    );

    // Skills are fetched through super-skills and named by path before the prompt.
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.install_super_skills();
    fake.write_config(
        "default",
        "code-lens: { vendor: claude, model: opus, effort: high, skills: [code-essentials-kit, test-tdd] }\n",
    );
    fake.set("stdout", SKILL_READING_STREAM);
    let stream = fake.stdout_of(&[
        "run",
        "--purpose",
        "code-lens",
        "--label",
        "auth module",
        "the task itself",
    ]);
    assert_eq!(
        fake.stdin(),
        "Before you start, read each of these skill files in full and follow them:\n\
         - /skills-store/abc123def456/code-essentials-kit/SKILL.md\n\
         - /skills-store/abc123def456/test-tdd/SKILL.md\n\
         A skill names its other files as `<skill>/<file>`; those paths start at \
         /skills-store/abc123def456.\n\
         Your task follows.\n\nthe task itself",
        "the preface that names each skill"
    );
    let started = only(&events(&stream), "started").clone();
    assert_eq!(
        (&started["skills"], &started["skills_version"]),
        (
            &json!(["code-essentials-kit", "test-tdd"]),
            &json!("sha256:abc123def4567890")
        ),
        "the skills and their version are in the started event"
    );
    let record = fake.stdout_of(&["show"]);
    assert!(
        record.contains(
            " skills=code-essentials-kit,test-tdd skills_version=sha256:abc123def4567890 \
             skills_read=test-tdd/SKILL.md skills_from=config\n"
        ),
        "the record names the one skill file the agent read:\n{record}"
    );
    let root = fake.work().display().to_string();
    let item = |skill: &str, file: &str| json!({"skill": skill, "file": file});
    assert_eq!(
        fake.skills_calls()[1..],
        [
            json!({"skills": ["code-essentials-kit"]}),
            json!({"root": root, "items": [
                item("code-essentials-kit", "SKILL.md"),
                item("code-essentials-kit", "rust.md"),
            ]}),
            json!({"skills": ["test-tdd"]}),
            json!({"root": root, "items": [item("test-tdd", "SKILL.md")]}),
            json!({"skills": ["code-comments"]}),
            json!({"root": root, "items": [item("code-comments", "SKILL.md")]}),
        ],
        "one `head` to check the names, then the files of each skill by name, and last those \
         of the skill a molecule links to, which the preface does not name"
    );
    // A resumed run keeps purpose, label and skills, and sends no second preface.
    let stream = fake.stdout_of(&["run", "--resume", "1", "second"]);
    assert_eq!(fake.stdin(), "second", "the resumed prompt has no preface");
    let resumed = only(&events(&stream), "started").clone();
    assert_eq!(
        (
            &resumed["purpose"],
            &resumed["label"],
            &resumed["skills"],
            &resumed["resumed_from"]
        ),
        (
            &json!("code-lens"),
            &json!("auth module"),
            &json!(["code-essentials-kit", "test-tdd"]),
            &json!(1)
        ),
        "the resumed run keeps what the first one had"
    );
    assert_eq!(fake.skills_calls().len(), 7, "the resume fetched nothing");

    // An unknown skill, or no super-skills, refuses the run; in a job it is a halt,
    // which stops every agent of the job.
    let config = "code-lens: { vendor: claude, model: opus, effort: high, skills: [test-tdd, code-magic] }\n";
    let without = Fake::replaying("claude", "claude_tool.jsonl");
    without.write_config("default", config);
    assert_eq!(
        without.refused(&["run", "--purpose", "code-lens", "x"], 1),
        "error: the skills test-tdd, code-magic need `super-skills`, which is not on PATH; \
         install it or use a purpose with no skills\n",
        "a skill with no super-skills"
    );
    assert_eq!(without.stdout_of(&["halt", "show"]), "", "nothing to clear");
    let with = Fake::replaying("claude", "claude_tool.jsonl");
    with.write_config("default", config);
    with.install_super_skills();
    let in_a_job = with
        .super_code(&["run", "--purpose", "code-lens", "x"])
        .env("SUPER_CODE_JOB", "1")
        .output()
        .expect("super-code runs");
    assert_eq!(in_a_job.status.code(), Some(3), "a halt");
    assert_eq!(
        String::from_utf8_lossy(&in_a_job.stderr),
        "super-code HALT: skill-missing: super-skills does not hold the skill `code-magic`; it \
         holds: design-grill-me, agent-prompt-validation, code-essentials-kit, test-tdd, audit-smells-kit, code-names-and-types, code-simplicity, \
         audit-architecture-kit, test-kinds, code-comments, git-commit\n",
        "a skill super-skills does not hold"
    );
    assert_eq!(
        crate::support::listed_runs(&with),
        "",
        "no run is recorded for a missing skill"
    );
    assert_eq!(with.args(), None, "no vendor starts for a missing skill");
}

/// A Claude stream whose agent reads one of the two skill files it was given,
/// a file outside them, and lists a skill's folder, which names no file.
const SKILL_READING_STREAM: &str = r#"{"type":"system","subtype":"init","session_id":"00000000-0000-4000-8000-000000000201","model":"claude-opus-5-5"}
{"type":"assistant","message":{"id":"msg_fixture_01","content":[{"type":"tool_use","id":"toolu_fixture_01","name":"Read","input":{"file_path":"/skills-store/abc123def456/test-tdd/SKILL.md"}}]},"session_id":"00000000-0000-4000-8000-000000000201"}
{"type":"assistant","message":{"id":"msg_fixture_02","content":[{"type":"tool_use","id":"toolu_fixture_02","name":"Read","input":{"file_path":"/skills-store/abc123def456/code-other/SKILL.md"}}]},"session_id":"00000000-0000-4000-8000-000000000201"}
{"type":"assistant","message":{"id":"msg_fixture_03","content":[{"type":"tool_use","id":"toolu_fixture_03","name":"Bash","input":{"command":"ls /skills-store/abc123def456/test-tdd"}}]},"session_id":"00000000-0000-4000-8000-000000000201"}
{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"00000000-0000-4000-8000-000000000201"}
"#;
