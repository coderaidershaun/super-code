//! Provides profile and skill resolution checks, to support editable configuration
//! so that malformed choices are explained before a vendor starts.

use super::vendors::tools;
use crate::support::{Fake, assert_has, events, listed_runs, only, stderr_of};
use serde_json::json;
use std::fs;

const RUN: [&str; 4] = ["run", "--purpose", "code-lens", "x"];
const CHECK: [&str; 2] = ["config", "check"];
pub(super) const LENS: &str = "code-lens: { vendor: claude, model: haiku, effort: low }\n";

/// A project before the default profile has been written.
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
    fake.stdout_of(&CHECK);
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

/// An orchestration table written before the policy and the concerns.
const ONE_ROLE_TABLE: &str = "\
questions: { hard: Is it hard? }
step_up: { when_any: [hard] }
roles: { freehand: { worker: { purpose: code-lens } } }
loop: { step_up_after: 2, block_after: 4, max_rounds: 8, on_block: request }
clean: { small_below: 50, small: code-lens, lenses: [], lens_timeout_s: 60 }
";

#[test]
fn first_list_writes_and_announces_the_default_but_preserves_edits() {
    let fake = bare_project();
    let list = || fake.super_code(&["config", "list"]).assert().success();
    let first = list();
    let note = stderr_of(first.get_output());
    let suffix = "config-default.yaml, the default config; edit it to choose the agents\n";
    assert!(note.starts_with("note: wrote "));
    assert!(note.ends_with(suffix), "{note}");
    let path = ".super-code/config-default.yaml";
    let written = fake.read(path);
    assert!(written.starts_with("# Which agent does each kind of work"));
    assert!(written.contains("copy this file to `config-<name>.yaml`"));
    let listed = String::from_utf8_lossy(&first.get_output().stdout);
    let names = listed.lines().map(|line| line.split(' ').nth(1).unwrap());
    let expected = "purpose=code-clean-orchestration purpose=code-lead purpose=code-orchestration \
        purpose=git-commit purpose=prompt-improve purpose=system-1 purpose=tier-challenger purpose=tier-frontier \
        purpose=tier-small purpose=tier-standard purpose=tier-strong";
    assert_eq!(names.collect::<Vec<_>>().join(" "), expected);
    let strong =
        "config=default purpose=tier-strong vendor=claude model=opus effort=medium skills=-\n";
    assert!(listed.contains(strong));
    fake.write(path, LENS);
    assert!(!stderr_of(list().get_output()).contains("wrote"));
    assert_eq!(fake.read(path), LENS);
}

#[test]
fn strict_profiles_reject_unknown_keys_and_incompatible_model_choices() {
    let fake = tools("claude");
    let fault = |yaml: &str| {
        fake.write_config("default", yaml);
        fake.refused(&RUN, 1)
    };
    let vendors =
        "unknown variant `gemini`, expected one of `claude`, `codex`, `agy`, `cursor`, `copilot`";
    let efforts =
        "unknown variant `ultra`, expected one of `low`, `medium`, `high`, `xhigh`, `max`";
    for (from, to, reason) in [
        ("low", "low, temperature: 1", "unknown field `temperature`"),
        ("claude", "gemini", vendors),
        ("low", "ultra", efforts),
        ("model: haiku, ", "", "missing field `model`"),
        ("vendor: claude, ", "", "missing field `vendor`"),
    ] {
        let error = fault(&LENS.replace(from, to));
        let invalid = "config-default.yaml is not a valid config";
        assert_has(&error, &[invalid, reason]);
    }
    let lowered = "code-lens: { vendor: claude, model: claude-sonnet-4-6, effort: xhigh }";
    let reason = "config-default.yaml, purpose code-lens: claude cannot run model claude-sonnet-4-6 \
        at effort xhigh; it accepts low, medium, high, max for that model; pass --allow-inexact to run anyway\n";
    assert!(fault(lowered).ends_with(reason));
    let cursor = "code-lens: { vendor: cursor, model: composer-2.5, effort: high }";
    assert!(fault(cursor).contains("which names no effort, at effort high"));
    let bad = "names the purpose `Code_Lens`; a purpose is lowercase words joined by hyphens";
    assert!(fault(&LENS.replace("code-lens", "Code_Lens")).contains(bad));
    assert_eq!(fake.calls(), 0);
}

#[test]
fn missing_purposes_name_only_the_profiles_actually_searched() {
    let fake = tools("claude");
    let audit = LENS.replace("code-lens", "code-clean-audit");
    fake.write_config("default", &format!("{LENS}{audit}"));
    fake.write_config("cheap", &LENS.replace("code-lens", "code-plan"));
    let args = ["run", "--purpose", "code-magic", "x"];
    let error = "error: no purpose `code-magic` in";
    let list = "config-default.yaml; the purposes are: code-clean-audit, code-lens";
    assert_eq!(fake.refused(&args, 1), format!("{error} {list}\n"));
    let named = [&args[..], &["--config", "cheap"]].concat();
    let message = format!("{error} config-cheap.yaml or {list}, code-plan\n");
    assert_eq!(fake.refused(&named, 1), message);
    let absent = fake.refused(&["run", "x"], 2);
    assert!(absent.contains("--purpose <PURPOSE>"));
    let invalid = fake.refused(&["run", "--purpose", "Code Lens", "x"], 2);
    assert!(invalid.contains("lowercase words joined by hyphens"));
    let args = ["run", "--purpose", "code-lens", "--config", "fast", "x"];
    let missing = fake.refused(&args, 1);
    let suffix = "config-fast.yaml does not exist; the configs are: cheap, default\n";
    assert!(missing.starts_with("error: no config named `fast`: ") && missing.ends_with(suffix));
    assert_eq!(fake.calls(), 0);
}

#[test]
fn config_check_reports_every_fault_and_lists_only_valid_files() {
    let fake = Fake::without_vendor();
    fake.install_super_skills();
    fake.write_config("default", &LENS.replace("low", "low, skills: [test-tdd]"));
    fake.write_config("cheap", LENS);
    fake.write_config("orchestration", ONE_ROLE_TABLE);
    let good = "ok config-orchestration.yaml\nok policy.md\n";
    let default = "ok config-default.yaml purposes=1\n";
    let all = format!("{good}ok config-cheap.yaml purposes=1\n{default}");
    assert_eq!(fake.stdout_of(&CHECK), all);
    fake.write_config("cheap", &LENS.replace("low", "low, skills: [code-magic]"));
    fake.write_config("wrong", "code-lens: { vendor: claude, model: haiku }");
    let valid = format!("{good}{default}");
    let output = fake.super_code(&CHECK).assert().code(1).stdout(valid);
    let errors = stderr_of(output.get_output());
    let expected = [
        "invalid config-cheap.yaml: super-skills does not hold the skill `code-magic`",
        "invalid config-wrong.yaml: ",
        "missing field `effort`",
        "note: config-orchestration.yaml still has questions, step_up, roles, \
        loop.step_up_after, clean.small_below, clean.small, clean.lenses, clean.lens_timeout_s, which \
        policy.md and clean.concerns now decide; they are ignored\n",
    ];
    assert_has(&errors, &expected);
    assert!(errors.ends_with("error: 2 config file(s) are invalid\n"));
}

#[test]
fn skills_are_fetched_with_links_once_and_only_actual_reads_are_reported() {
    let fake = tools("claude");
    fake.install_super_skills();
    let config = "code-lens: { vendor: claude, model: opus, effort: high, skills: [code-essentials-kit, test-tdd] }";
    fake.write_config("default", config);
    fake.set("stdout", SKILL_READING_STREAM);
    let mut run = fake.super_code(&RUN[..3]);
    run.args(["--label", "auth module", "the task itself"]);
    let stream = events(&crate::support::stdout(run));
    let preface = "Before you start, read each of these skill files in full and follow them:
- /skills-store/abc123def456/code-essentials-kit/SKILL.md
- /skills-store/abc123def456/test-tdd/SKILL.md
A skill names its other files as `<skill>/<file>`; those paths start at /skills-store/abc123def456.
Your task follows.

the task itself";
    assert_eq!(fake.stdin(), preface);
    let started = only(&stream, "started");
    let skills = json!(["code-essentials-kit", "test-tdd"]);
    assert_eq!(started["skills"], skills);
    assert_eq!(started["skills_version"], "sha256:abc123def4567890");
    let report = " skills=code-essentials-kit,test-tdd skills_version=sha256:abc123def4567890 \
                skills_read=test-tdd/SKILL.md skills_from=config\n";
    assert!(fake.stdout_of(&["show"]).contains(report));
    let calls = fake.skills_calls();
    assert_eq!(calls.len(), 7);
    let names = ["code-essentials-kit", "test-tdd", "code-comments"];
    for (pair, skill) in calls[1..].chunks(2).zip(names) {
        assert_eq!(pair[0], json!({"skills":[skill]}));
        let mut items = vec![json!({"skill":skill,"file":"SKILL.md"})];
        if skill == names[0] {
            items.push(json!({"skill":skill,"file":"rust.md"}));
        }
        assert_eq!(pair[1], json!({"root":fake.work(),"items":items}));
    }
    let resumed = events(&fake.stdout_of(&["run", "--resume", "1", "second"]));
    let next = only(&resumed, "started");
    assert_eq!(fake.stdin(), "second");
    assert_eq!(next["purpose"], "code-lens");
    assert_eq!(next["label"], "auth module");
    assert_eq!(next["skills"], skills);
    assert_eq!(next["resumed_from"], 1);
    assert_eq!(fake.skills_calls(), calls);
}

#[test]
fn missing_skills_halt_only_inside_a_job() {
    let fake = tools("claude");
    let unknown = LENS.replace("low", "low, skills: [test-tdd, code-magic]");
    fake.write_config("default", &unknown);
    let missing = "error: the skills test-tdd, code-magic need `super-skills`, which is not on PATH; \
         install it or use a purpose with no skills\n";
    assert_eq!(fake.refused(&RUN, 1), missing);
    assert_eq!(fake.stdout_of(&["halt", "show"]), "");
    fake.install_super_skills();
    let expected = "super-code HALT: skill-missing: super-skills does not hold the skill `code-magic`; it \
        holds: design-grill-me, agent-prompt-validation, code-essentials-kit, test-tdd, audit-smells-kit, code-names-and-types, code-simplicity, \
        audit-architecture-kit, test-kinds, code-comments, git-commit\n";
    let mut run = fake.super_code(&RUN);
    let halted = run.env("SUPER_CODE_JOB", "1").assert().code(3);
    halted.stderr(expected);
    assert!(listed_runs(&fake).is_empty());
    assert_eq!(fake.calls(), 0);
}

/// A Claude stream whose agent reads one of the two skill files it was given,
/// a file outside them, and lists a skill's folder, which names no file.
const SKILL_READING_STREAM: &str = r#"{"type":"system","subtype":"init","session_id":"00000000-0000-4000-8000-000000000201","model":"claude-opus-5-5"}
{"type":"assistant","message":{"id":"msg_fixture_01","content":[{"type":"tool_use","id":"toolu_fixture_01","name":"Read","input":{"file_path":"/skills-store/abc123def456/test-tdd/SKILL.md"}}]},"session_id":"00000000-0000-4000-8000-000000000201"}
{"type":"assistant","message":{"id":"msg_fixture_02","content":[{"type":"tool_use","id":"toolu_fixture_02","name":"Read","input":{"file_path":"/skills-store/abc123def456/code-other/SKILL.md"}}]},"session_id":"00000000-0000-4000-8000-000000000201"}
{"type":"assistant","message":{"id":"msg_fixture_03","content":[{"type":"tool_use","id":"toolu_fixture_03","name":"Bash","input":{"command":"ls /skills-store/abc123def456/test-tdd"}}]},"session_id":"00000000-0000-4000-8000-000000000201"}
{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"00000000-0000-4000-8000-000000000201"}
"#;
