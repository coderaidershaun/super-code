//! Tests that `run` fits a prompt to the model that receives it: it appends the
//! notes' fixed texts, or on `--fit-prompt improve` runs the rewrite that the
//! system-1 check calls for.

use serde_json::json;

use crate::decide::claude_stream;
use crate::support::{Fake, events, only};

/// system-1 and prompt-improve on the fake `claude`, and one purpose to run.
const CONFIG: &str = "\
system-1: { vendor: claude, model: haiku, effort: low }
prompt-improve: { vendor: claude, model: sonnet, effort: medium }
ask-claude: { vendor: claude, model: haiku, effort: low }
";

/// Small notes with one check of each severity and one fixed text, which
/// only Haiku at low effort is given.
pub const NOTES: &str = "\
texts:
  stop: Stop when the tests pass. Report what you ran.
default:
  base:
    checks:
      no_done: [major, Does it lack a way to tell it is done?]
      force_words: [minor, Does it use capitals for force?]
      tier: [advice, Is the model too small for this?]
    guide: Say the result wanted.
vendors:
  claude:
    aliases: { haiku: claude-haiku-5-5, opus: claude-opus-5-5 }
    base: { guide: Claude reads never as absolute. }
    models:
      claude-opus-5-5: {}
      claude-haiku-5-5:
        effort:
          low: { append: [stop] }
";

const VAGUE: &str = "Make src/parse.rs faster.";
const IMPROVED: &str = "Make src/parse.rs faster. Done when its benchmark shows a lower time.";

pub fn fitting() -> Fake {
    let fake = Fake::without_vendor();
    fake.install("claude");
    fake.write_config("default", CONFIG);
    fake.write_config("prompt", NOTES);
    fake
}

/// The fake answers the check with these reasons, and the improver with `prompt`.
pub fn answers(fake: &Fake, reasons: &[&str], improve: bool, prompt: &str) {
    let check = json!({"improve": improve, "reasons": reasons});
    fake.set("stdout-1", &claude_stream(&check.to_string()));
    let rewrite = json!({"prompt": prompt, "changes": ["named the check"], "unresolved": []});
    fake.set("stdout-2", &claude_stream(&rewrite.to_string()));
    fake.set("stdout", &claude_stream(r#"{"done":true}"#));
}

#[test]
fn run_appends_the_fixed_text_of_the_model_once_and_records_it() {
    let fake = fitting();
    fake.set("stdout", &claude_stream("done"));

    let stream = fake.stdout_of(&["run", "--purpose", "ask-claude", "Add a test."]);

    assert_eq!(
        fake.stdin(),
        "Add a test.\n\nStop when the tests pass. Report what you ran."
    );
    let started = only(&events(&stream), "started").clone();
    assert_eq!(
        started["prompt_fit"],
        json!({"how": "appended", "resolved": "claude/claude-haiku-5-5/low", "texts": 1})
    );
    assert_eq!(fake.calls(), 1, "no model call to fit the prompt");

    fake.stdout_of(&[
        "run",
        "--purpose",
        "ask-claude",
        "Stop when the tests pass. Then go.",
    ]);
    assert_eq!(fake.stdin(), "Stop when the tests pass. Then go.");

    let stream = fake.stdout_of(&[
        "run",
        "--purpose",
        "ask-claude",
        "--fit-prompt",
        "none",
        "Add a test.",
    ]);
    assert_eq!(fake.stdin(), "Add a test.");
    assert!(
        only(&events(&stream), "started")
            .get("prompt_fit")
            .is_none()
    );
}

#[test]
fn run_with_improve_checks_rewrites_then_runs_the_rewritten_prompt() {
    let fake = fitting();
    answers(&fake, &["no_done"], true, IMPROVED);

    let stream = fake.stdout_of(&[
        "run",
        "--purpose",
        "ask-claude",
        "--fit-prompt",
        "improve",
        VAGUE,
    ]);

    assert_eq!(fake.calls(), 3);
    assert_eq!(fake.stdin(), IMPROVED);
    let started = only(&events(&stream), "started").clone();
    assert_eq!(started["prompt_fit"]["how"], "improved");
    assert_eq!(started["prompt_fit"]["check_run"], 1);
    assert_eq!(started["prompt_fit"]["improve_run"], 2);
}

#[test]
fn freehand_gets_nothing_appended_unless_the_caller_asks() {
    let fake = fitting();
    fake.write_config(
        "default",
        "freehand: { vendor: claude, model: haiku, effort: low }\n",
    );
    fake.set("stdout", &claude_stream("done"));

    let stream = fake.stdout_of(&["run", "--purpose", "freehand", "Add a test."]);

    assert_eq!(fake.stdin(), "Add a test.");
    assert!(
        only(&events(&stream), "started")
            .get("prompt_fit")
            .is_none()
    );
    fake.stdout_of(&[
        "run",
        "--purpose",
        "freehand",
        "--fit-prompt",
        "append",
        "Add a test.",
    ]);
    assert_eq!(
        fake.stdin(),
        "Add a test.\n\nStop when the tests pass. Report what you ran."
    );
}
