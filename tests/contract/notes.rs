//! Provides the contract of the orchestration table and the prompt notes as files a
//! person edits — a table that names what does not exist, and notes merged layer by
//! layer — to support files read strictly so that a fault is named before a job or a
//! run is built on it.

use std::fs;

use serde_json::json;

use crate::support::streams::claude_stream;
use crate::support::{Fake, stderr_of};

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

/// The note `super-code prompt` gave for `args`, and the prompt of the check it asked.
fn fitted(fake: &Fake, args: &[&str]) -> (String, String) {
    fake.set(
        "stdout",
        &claude_stream(&json!({"improve": false, "reasons": []}).to_string()),
    );
    let calls = fake.calls();
    let output = fake
        .super_code(&[&["prompt", "--vendor"], args, &["Tidy src/a.rs."]].concat())
        .output()
        .expect("prompt");
    assert!(
        output.status.success(),
        "prompt {args:?}: {}",
        stderr_of(&output)
    );
    let (_, check) = fake.call(calls + 1);
    (stderr_of(&output), check)
}

#[test]
fn the_table_and_the_prompt_notes_are_read_as_their_formats_say() {
    // A table that names a missing purpose, an unknown question or an unknown lens.
    let fake = Fake::without_vendor();
    fake.install_super_skills();
    fake.write_config(
        "default",
        "freehand: { vendor: claude, model: opus, effort: high }\n",
    );
    let errors = fake.refused(&["config", "check"], 1);
    assert!(
        errors.contains("the orchestration table")
            && errors.contains(
                "invalid config-orchestration.yaml: challenger.challenger names `challenger`, which no config holds;"
            ),
        "a table that names a purpose no config holds: {errors}"
    );
    let table = fs::read_to_string(fake.config_path("orchestration")).expect("the written table");
    fake.write_config(
        "orchestration",
        &table
            .replace(
                "when: [volume, checkable, not hard]",
                "when: [volume, checkable, not shiny]",
            )
            .replace("lens: prune,", "lens: polish,"),
    );
    let errors = fake.refused(&["config", "check"], 1);
    assert!(
        errors.contains("`not shiny` names no question")
            && errors.contains(
                "clean.lenses names `polish`; a lens is one of prune, ergonomics, architecture, tests, commenting"
            ),
        "a table that names an unknown question and lens: {errors}"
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
    let (note, check) = fitted(&fake, &["claude", "--model", "opus", "--effort", "medium"]);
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
    let (_, check) = fitted(&fake, &["claude", "--model", "opus", "--effort", "low"]);
    assert!(
        check.contains("- goal (major)") && !check.contains("force"),
        "a layer's null takes a check away:\n{check}"
    );
    let (_, check) = fitted(&fake, &["claude", "--model", "opus", "--effort", "high"]);
    assert!(
        !check.contains("- goal (major)"),
        "a later layer turns a check into advice:\n{check}"
    );
    let (note, _) = fitted(&fake, &["claude", "--model", "claude-next-9"]);
    assert!(
        note.contains("for claude/(default)/-"),
        "an unknown model takes the vendor's layers: {note}"
    );
    let (note, check) = fitted(&fake, &["codex", "--model", "gpt-6-luna"]);
    assert!(
        note.contains("for default ") && check.contains("- goal (major)"),
        "a vendor with no entry takes the default layers: {note}"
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
        let broken = fake
            .super_code(&["prompt", "--vendor", "claude", "x"])
            .output()
            .expect("prompt");
        let said = stderr_of(&broken);
        assert!(
            broken.status.success()
                && String::from_utf8_lossy(&broken.stdout) == "x\n"
                && said.contains(fault),
            "broken notes leave the prompt unchanged and say why: {notes}: {said}"
        );
    }

    // The built-in notes: a `like` target gives its base but not its append.
    fs::remove_file(fake.config_path("prompt")).expect("remove the notes");
    let (note, check) = fitted(
        &fake,
        &["agy", "--model", "claude-sonnet-5-5", "--effort", "low"],
    );
    assert!(
        note.starts_with("note: wrote "),
        "the built-in notes are written: {note}"
    );
    assert!(
        check.contains("- ideas_unmarked "),
        "the `like` target's checks are asked:\n{check}"
    );
    let (note, check) = fitted(&fake, &["agy", "--model", "gemini-4-hydrogen-xhigh"]);
    assert!(
        note.contains("for agy/gemini-4-hydrogen/xhigh") && check.contains("- overthink "),
        "agy takes the effort from the model id: {note}\n{check}"
    );
}
