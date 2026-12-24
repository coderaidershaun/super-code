//! Provides orchestration and prompt contracts, to support layered configuration
//! so that a broken policy blocks startup and bad notes leave the prompt intact.

use super::vendors::tools;
use crate::support::streams::claude_stream;
use crate::support::{Fake, assert_has, fitted_run};
use super_code::config::prompt::{PromptNotes, Receiver, Severity};
use super_code::vendors::{
    Effort::{High, Medium},
    VendorName::*,
};

#[test]
fn config_reports_all_policy_and_table_faults_before_packets_can_start() {
    let fake = Fake::without_vendor();
    fake.install_super_skills();
    let check = ["config", "check"];
    let table = |clean: &str| {
        let limits = "loop: { step_up_after: 2, block_after: 4, max_rounds: 8, on_block: request }";
        fake.write_config("orchestration", &format!("{limits}\nclean: {clean}\n"));
    };
    let duplicate = "{ title: x, description: y }";
    let bad = "{ title: Dead Code, description: Remove it. }";
    table(&format!(
        "{{ concerns: [{bad}, {duplicate}, {duplicate}] }}"
    ));
    let path = ".super-code/policy.md";
    let text = "Start agents with `super-code run`, and judge with `super-code judge`.\n";
    fake.write(path, text);
    let invalid = "clean.concerns has the title `Dead Code`";
    let policy = "policy.md: it names `super-code judge`, which is no command";
    let table_fault = format!("config-orchestration.yaml: {invalid}");
    let title = format!("invalid {table_fault}; a title is lowercase words joined by hyphens");
    let policy_fault = format!("invalid {policy}");
    let errors = fake.refused(&check, 1);
    let repeated = "clean.concerns names `x` twice";
    assert_has(&errors, &[&title, repeated, &policy_fault]);
    std::fs::create_dir_all(fake.job_file("")).unwrap();
    let halt = fake.refused(&["packets", "ready", "1"], 3);
    let start = format!("super-code HALT: config-orchestration-invalid: {table_fault}");
    assert!(halt.starts_with(&start), "{halt}");
    assert_has(&halt, &[&format!(". {policy}")]);
    table("{ concerns: [{ title: docs, description: y, skills: [test-tdd, code-magic] }] }");
    let reason = "invalid config-orchestration.yaml: clean.concerns: super-skills does not hold the skill `code-magic`";
    fake.rejects(&check, reason);
    fake.write(path, " ");
    table("{ concerns: [], minutes: 0 }");
    let limits = [
        "clean.concerns names no concern",
        "clean.minutes and clean.max_runs",
        "it is empty",
    ];
    assert_has(&fake.refused(&check, 1), &limits);
    fake.write(path, "word ".repeat(2501));
    let invalid = "loop: { block_after: 1, max_rounds: 0, on_block: request }";
    fake.write_config("orchestration", invalid);
    let max_words = "it has 2501 words; at most 2500";
    let bounds = ["loop needs 1 < block_after <= max_rounds", max_words];
    assert_has(&fake.refused(&check, 1), &bounds);
}

#[test]
fn a_required_concern_must_fit_on_one_worker_even_when_total_skill_capacity_is_enough() {
    let fake = Fake::without_vendor();
    let rules = "skills_max: 3
loop: { block_after: 5, max_rounds: 10, on_block: request }
clean:
  max_runs: 2
  required: [one, two, three]
  concerns:
    - { title: one, description: One, skills: [a, b] }
    - { title: two, description: Two, skills: [c, d] }
    - { title: three, description: Three, skills: [e, f] }
";
    let faults = |text: &str| {
        fake.write_config("orchestration", text);
        super_code::config::orchestration::Table::load(&fake.work())
            .unwrap()
            .faults()
    };
    assert_has(&faults(rules).join(" "), &["at least 3 runs"]);
    assert!(faults(&rules.replace("[c, d]", "[a, d]")).is_empty());
    assert!(faults(&rules.replace("max_runs: 2", "max_runs: 3")).is_empty());
}

const LAYERED: &str = "\
texts: { a: Text A., b: Text B. }
default:
  base: { checks: { goal: [major, Goal?], force: [major, Force?], tone: [minor, Tone?] }, guide: All. }
vendors:
  claude:
    aliases: { opus: claude-opus-5-5 }
    base: { guide: Claude., append: [a] }
    effort:
      low: { checks: { force: null } }
    models:
      claude-opus-5-5:
        base: { checks: { steps: [major, Steps?] }, guide: Opus. }
        effort:
          high: { append: [], checks: { goal: [advice, Goal here?] } }
";

#[test]
fn fit_merges_model_and_effort_layers_before_asking_only_major_checks() {
    let fake = crate::support::job::project();
    let fit = |vendor: &str, model: &str, effort: &str| {
        let purposes = "system-1: { vendor: claude, model: haiku, effort: low }\n\
                      prompt-improve: { vendor: claude, model: sonnet, effort: medium }";
        let target = format!("fit: {{ vendor: {vendor}, model: {model}, effort: {effort} }}");
        fake.write_config("default", &format!("{purposes}\n{target}"));
        let first = fake.calls() + 1;
        let (_, note) = fitted_run(&fake, "fit", "Tidy src/a.rs.");
        (note, fake.call(first).1)
    };
    fake.write_config("prompt", LAYERED);
    let opus = |effort| fit("claude", "opus", effort);
    let (note, check) = opus("medium");
    assert!(note.contains("for claude/claude-opus-5-5/medium"));
    for (id, text) in [("goal", "Goal?"), ("steps", "Steps?"), ("force", "Force?")] {
        assert_has(&check, &[&format!("- {id} (major): {text}")]);
    }
    assert!(!check.contains("tone"));
    let (_, low) = opus("low");
    assert!(low.contains("- goal (major)") && !low.contains("force"));
    assert!(!opus("high").1.contains("- goal (major)"));
    let (note, check) = fit("codex", "gpt-5.6-luna", "medium");
    assert!(note.contains("for default ") && check.contains("- goal (major)"));
    std::fs::remove_file(fake.config_path("prompt")).unwrap();
    let (note, check) = fit("agy", "claude-sonnet-5-5", "low");
    assert!(note.starts_with("note: wrote ") && check.contains("- ideas_unmarked "));
    let (note, check) = fit("agy", "gemini-4-hydrogen-xhigh", "xhigh");
    assert!(note.contains("for agy/gemini-4-hydrogen/xhigh") && check.contains("- overthink "));
}

#[test]
fn empty_append_clears_text_and_broken_notes_explain_why_the_prompt_was_preserved() {
    let fake = tools("claude");
    fake.write_config(
        "default",
        "ask-opus: { vendor: claude, model: opus, effort: medium }\n\
         ask-opus-high: { vendor: claude, model: opus, effort: high }\n",
    );
    fake.write_config("prompt", LAYERED);
    fake.set("stdout", &claude_stream("done"));
    for (purpose, prompt) in [
        ("ask-opus", "Add a test.\n\nText A."),
        ("ask-opus-high", "Add a test."),
    ] {
        fake.stdout_of(&["run", "--purpose", purpose, "Add a test."]);
        assert_eq!(fake.stdin(), prompt);
    }
    let broken = |notes: &str, reason: &str| {
        fake.write_config("prompt", notes);
        let (given, said) = fitted_run(&fake, "ask-opus", "x");
        assert_eq!(given.as_deref(), Some("x"), "{notes}");
        assert_has(&said, &[reason]);
    };
    broken("vendors: [", "is not a valid config");
    let family = "vendors: { claude: { family: unknown } }";
    broken(family, "which is not under families");
    let bad_append = "vendors: { claude: { base: { append: [missing] } } }";
    let missing = "is not valid: append names `missing`, which is not under texts";
    broken(bad_append, missing);
    for like in ["nothing", "gemini/x", "codex/x", "claude/x"] {
        let model = format!("vendors:\n  claude:\n    models:\n      m: {{ like: {like} }}");
        let reason = format!("claude/m is like `{like}`, which is no vendor/model of the file");
        broken(&model, &reason);
    }
}

#[test]
fn built_in_family_text_and_rewrite_boundaries_follow_the_model_across_vendors() {
    let fake = Fake::without_vendor();
    std::fs::remove_file(fake.config_path("prompt")).unwrap();
    assert!(super_code::config::prompt::write_default(&fake.work()).unwrap());
    let notes = PromptNotes::load(&fake.work()).unwrap();
    let receiver = |vendor, model: &str, effort| Receiver {
        vendor,
        model: Some(model.into()),
        effort: Some(effort),
        attended: false,
    };
    let agent = "No person will";
    let stop = "If the task";
    let gpt = &[agent, "The task is", "In your final", stop][..];
    let gemini = &[agent, "Change only the", "Before you end,", stop][..];
    let sonnet = &["Keep working until", "When the work", stop][..];
    let basic = &[agent, stop][..];
    for (vendor, model, effort, expected) in [
        (Codex, "gpt-6-luna", High, gpt),
        (Copilot, "gpt-6.2-sol", Medium, gpt),
        (Cursor, "gpt-5.4-high", High, gpt),
        (Agy, "gemini-4-carbon", Medium, gemini),
        (Copilot, "gemini-4-hydrogen", High, gemini),
        (Cursor, "composer-2.5", High, basic),
        (Claude, "fable", High, &[stop]),
        (Copilot, "claude-sonnet-5.5", Medium, sonnet),
    ] {
        let rules = notes.lookup(&receiver(vendor, model, effort));
        assert_eq!(rules.append.len(), expected.len(), "{model}");
        for (text, start) in rules.append.iter().zip(expected.iter().copied()) {
            let words = text.split_whitespace().take(3).collect::<Vec<_>>();
            assert_eq!(words.join(" "), start, "{model}");
        }
    }
    let mut attended = receiver(Codex, "gpt-6-luna", High);
    attended.attended = true;
    assert!(notes.lookup(&attended).append.is_empty());
    for (vendor, model) in [
        (Claude, "fable"),
        (Codex, "gpt-6.2-sol"),
        (Agy, "gemini-4-hydrogen"),
    ] {
        let rules = notes.lookup(&receiver(vendor, model, High));
        for id in ["authority", "requirements", "delegation", "data"] {
            assert!(rules.never.contains_key(id), "{model} lost {id}");
        }
        for id in ["no_scope", "no_done", "mode_unclear", "native_delegation"] {
            assert_eq!(rules.checks[id].0, Severity::Major, "{model} lost {id}");
        }
    }
}
