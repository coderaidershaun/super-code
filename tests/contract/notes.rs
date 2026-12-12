//! Provides the contract of the orchestration table, the policy and the prompt notes as
//! files a person edits — a faulty concern or command named, and notes merged layer by
//! layer — to support files read strictly so that a fault is named before a job or a
//! run is built on it.

use std::fs;

use serde_json::json;

use super_code::config::prompt::{PromptNotes, Receiver, Severity};
use super_code::vendors::{Effort, VendorName};

use crate::support::streams::claude_stream;
use crate::support::{Fake, fitted_run};

/// Notes in layers: a later layer replaces or removes a check, and an empty
/// append clears the texts.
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

/// The note `run --fit-prompt improve` gave on a purpose of `vendor`, `model`
/// and `effort`, and the prompt of the check it asked.
fn fitted(fake: &Fake, vendor: &str, model: &str, effort: &str) -> (String, String) {
    fake.write_config(
        "default",
        &format!(
            "system-1: {{ vendor: claude, model: haiku, effort: low }}\n\
             prompt-improve: {{ vendor: claude, model: sonnet, effort: medium }}\n\
             fit: {{ vendor: {vendor}, model: {model}, effort: {effort} }}\n"
        ),
    );
    fake.set(
        "stdout",
        &claude_stream(&json!({"improve": false, "reasons": []}).to_string()),
    );
    let calls = fake.calls();
    let (_, note) = fitted_run(fake, "fit", "Tidy src/a.rs.");
    let (_, check) = fake.call(calls + 1);
    (note, check)
}

#[test]
fn the_table_and_the_prompt_notes_are_read_as_their_formats_say() {
    // A table with a faulty concern, and a policy that names no command.
    let fake = Fake::without_vendor();
    fake.install_super_skills();
    fake.write_config(
        "default",
        "code-lens: { vendor: claude, model: opus, effort: high }\n",
    );
    fake.write_config(
        "orchestration",
        "loop: { step_up_after: 2, block_after: 4, max_rounds: 8, on_block: request }\n\
         clean: { concerns: [{ title: Dead Code, description: Remove it. }, { title: x, description: y }, { title: x, description: y }] }\n",
    );
    fs::write(
        fake.work().join(".super-code/policy.md"),
        "Start agents with `super-code run`, and judge with `super-code judge`.\n",
    )
    .expect("a policy");
    let errors = fake.refused(&["config", "check"], 1);
    assert!(
        errors.contains(
            "invalid config-orchestration.yaml: clean.concerns has the title `Dead Code`; a \
             title is lowercase words joined by hyphens"
        ) && errors.contains("clean.concerns names `x` twice")
            && errors
                .contains("invalid policy.md: it names `super-code judge`, which is no command"),
        "a faulty concern and policy: {errors}"
    );
    // No job is made ready on them: every orchestrator would work by both.
    fs::create_dir_all(fake.work().join(".super-code/jobs/1")).expect("a job folder");
    let halted = fake.refused(&["packets", "ready", "1"], 3);
    assert!(
        halted.starts_with(
            "super-code HALT: config-orchestration-invalid: config-orchestration.yaml: \
             clean.concerns has the title `Dead Code`"
        ) && halted.contains(". policy.md: it names `super-code judge`, which is no command"),
        "a job on a faulty table and policy: {halted}"
    );
    fake.write_config(
        "orchestration",
        "loop: { step_up_after: 2, block_after: 4, max_rounds: 8, on_block: request }\n\
         clean: { concerns: [{ title: docs, description: y, skills: [test-tdd, code-magic] }] }\n",
    );
    let errors = fake.refused(&["config", "check"], 1);
    assert!(
        errors.contains(
            "invalid config-orchestration.yaml: clean.concerns: super-skills does not hold the \
             skill `code-magic`"
        ),
        "a concern's skill the library does not hold: {errors}"
    );

    // The notes of a vendor, model and effort are their layers merged in order.
    let fake = Fake::without_vendor();
    fake.install("claude");
    fake.write_config(
        "default",
        "system-1: { vendor: claude, model: haiku, effort: low }\n\
         prompt-improve: { vendor: claude, model: sonnet, effort: medium }\n\
         ask-opus: { vendor: claude, model: opus, effort: medium }\n\
         ask-opus-high: { vendor: claude, model: opus, effort: high }\n",
    );
    fake.write_config("prompt", LAYERED);
    let (note, check) = fitted(&fake, "claude", "opus", "medium");
    assert!(
        note.contains("for claude/claude-opus-5-5/medium"),
        "an alias is its full id: {note}"
    );
    assert!(
        check.contains("- goal (major): Goal?")
            && check.contains("- steps (major): Steps?")
            && check.contains("- force (major): Force?")
            && !check.contains("tone"),
        "a model's checks join its vendor's; a minor check is not asked:\n{check}"
    );
    let (_, check) = fitted(&fake, "claude", "opus", "low");
    assert!(
        check.contains("- goal (major)") && !check.contains("force"),
        "a layer's null takes a check away:\n{check}"
    );
    let (_, check) = fitted(&fake, "claude", "opus", "high");
    assert!(
        !check.contains("- goal (major)"),
        "a later layer turns a check into advice:\n{check}"
    );
    let (note, check) = fitted(&fake, "codex", "gpt-5.6-luna", "medium");
    assert!(
        note.contains("for default ") && check.contains("- goal (major)"),
        "a vendor with no entry takes the default layers: {note}"
    );
    fake.write_config(
        "default",
        "ask-opus: { vendor: claude, model: opus, effort: medium }\n\
         ask-opus-high: { vendor: claude, model: opus, effort: high }\n",
    );
    fake.set("stdout", &claude_stream("done"));
    fake.stdout_of(&["run", "--purpose", "ask-opus", "Add a test."]);
    assert_eq!(
        fake.stdin(),
        "Add a test.\n\nText A.",
        "the vendor's text is appended"
    );
    fake.stdout_of(&["run", "--purpose", "ask-opus-high", "Add a test."]);
    assert_eq!(
        fake.stdin(),
        "Add a test.",
        "an empty append clears the texts"
    );

    // Notes that are no YAML, or name a text or model they do not hold, are refused.
    for (notes, fault) in [
        ("vendors: [", "is not a valid config"),
        (
            "vendors: { claude: { base: { append: [missing] } } }\n",
            "is not valid: append names `missing`, which is not under texts",
        ),
        (
            "vendors: { claude: { models: { m: { like: nothing } } } }\n",
            "claude/m is like `nothing`, which is no vendor/model of the file",
        ),
        (
            "vendors: { claude: { models: { m: { like: gemini/x } } } }\n",
            "claude/m is like `gemini/x`",
        ),
        (
            "vendors: { claude: { models: { m: { like: codex/x } } } }\n",
            "claude/m is like `codex/x`",
        ),
        (
            "vendors: { claude: { models: { m: { like: claude/x } } } }\n",
            "claude/m is like `claude/x`",
        ),
    ] {
        fake.write_config("prompt", notes);
        let (given, said) = fitted_run(&fake, "ask-opus", "x");
        assert!(
            given.as_deref() == Some("x") && said.contains(fault),
            "broken notes leave the prompt unchanged and say why: {notes}: {said}"
        );
    }

    // The built-in notes: a `like` target gives its base but not its append.
    fs::remove_file(fake.config_path("prompt")).expect("remove the notes");
    let (note, check) = fitted(&fake, "agy", "claude-sonnet-5-5", "low");
    assert!(
        note.starts_with("note: wrote "),
        "the built-in notes are written: {note}"
    );
    assert!(
        check.contains("- ideas_unmarked "),
        "the `like` target's checks are asked:\n{check}"
    );
    let (note, check) = fitted(&fake, "agy", "gemini-4-hydrogen-xhigh", "xhigh");
    assert!(
        note.contains("for agy/gemini-4-hydrogen/xhigh") && check.contains("- overthink "),
        "agy takes the effort from the model id: {note}\n{check}"
    );

    // The built-in notes give a model its family's lines through every vendor's CLI
    // that runs it, and the way out of an impossible task to every sub-agent.
    let notes = PromptNotes::load(&fake.work()).expect("the built-in notes load");
    let first_words = |vendor: VendorName, model: &str, effort: Effort| -> Vec<String> {
        let receiver = Receiver {
            vendor,
            model: Some(model.to_owned()),
            effort: Some(effort),
            attended: false,
        };
        let words = |text: &String| {
            text.split_whitespace()
                .take(3)
                .collect::<Vec<_>>()
                .join(" ")
        };
        notes.lookup(&receiver).append.iter().map(words).collect()
    };
    let gpt = [
        "No person will",
        "The task is",
        "In your final",
        "If the task",
    ];
    let gemini = [
        "No person will",
        "Change only the",
        "Before you end,",
        "If the task",
    ];
    for (vendor, model, effort, lines) in [
        (VendorName::Codex, "gpt-6-luna", Effort::High, &gpt[..]),
        (VendorName::Copilot, "gpt-6.2-sol", Effort::Medium, &gpt[..]),
        (VendorName::Cursor, "gpt-5.4-high", Effort::High, &gpt[..]),
        (
            VendorName::Agy,
            "gemini-4-carbon",
            Effort::Medium,
            &gemini[..],
        ),
        (
            VendorName::Copilot,
            "gemini-4-hydrogen",
            Effort::High,
            &gemini[..],
        ),
        (
            VendorName::Cursor,
            "composer-2.5",
            Effort::High,
            &["No person will", "If the task"][..],
        ),
        (
            VendorName::Claude,
            "fable",
            Effort::High,
            &["If the task"][..],
        ),
        (
            VendorName::Copilot,
            "claude-sonnet-5.5",
            Effort::Medium,
            &["Keep working until", "When the work", "If the task"][..],
        ),
    ] {
        assert_eq!(
            first_words(vendor, model, effort),
            lines,
            "the lines appended for {} {model} at {}",
            vendor.as_str(),
            effort.as_str()
        );
    }
    let attended = Receiver {
        vendor: VendorName::Codex,
        model: Some("gpt-6-luna".to_owned()),
        effort: Some(Effort::High),
        attended: true,
    };
    assert!(
        notes.lookup(&attended).append.is_empty(),
        "nothing is appended for an agent a person answers"
    );
    // A model-specific layer must keep the same boundaries on a rewrite.
    for (vendor, model) in [
        (VendorName::Claude, "fable"),
        (VendorName::Codex, "gpt-6.2-sol"),
        (VendorName::Agy, "gemini-4-hydrogen"),
    ] {
        let rules = notes.lookup(&Receiver {
            vendor,
            model: Some(model.to_owned()),
            effort: Some(Effort::High),
            attended: false,
        });
        for id in ["authority", "requirements", "delegation", "data"] {
            assert!(rules.never.contains_key(id), "{model} lost {id}");
        }
        for id in ["no_scope", "no_done", "mode_unclear", "native_delegation"] {
            assert_eq!(rules.checks[id].0, Severity::Major, "{model} lost {id}");
        }
    }
}
