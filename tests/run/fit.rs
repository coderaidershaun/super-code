//! Tests that a prompt is fitted to the model that receives it: `super-code prompt`
//! returns it improved or unchanged as the system-1 check says, the notes file is
//! written once and never overwritten, and `run` appends the notes' fixed texts.

use std::fs;

use serde_json::{Value, json};

use crate::decide::claude_stream;
use crate::support::{Fake, events, only, stderr_of};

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

fn record(fake: &Fake, run: &str) -> Value {
    serde_json::from_str(&fake.stdout_of(&["show", run, "--json"])).expect("json")
}

#[test]
fn a_prompt_with_a_major_finding_is_improved_and_both_texts_are_recorded() {
    let fake = fitting();
    answers(&fake, &["no_done", "tier"], true, IMPROVED);

    let assert = fake
        .super_code(&["prompt", "--vendor", "claude", "--model", "opus", VAGUE])
        .assert()
        .success();

    let output = assert.get_output();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("{IMPROVED}\n")
    );
    let stderr = stderr_of(output);
    assert!(
        stderr.starts_with(
            "note: improve=yes for claude/claude-opus-5-5/- (no_done, tier): prompt improved (runs 1 and 2)\n"
        ),
        "{stderr}"
    );
    assert!(
        stderr.contains("advice: tier: Is the model too small for this?"),
        "{stderr}"
    );
    let (_, check) = fake.call(1);
    assert!(check.contains("- no_done (major): Does it lack a way to tell it is done?"));
    assert!(check.contains(&format!("<prompt>\n{VAGUE}\n</prompt>")));
    assert!(!check.contains("force_words"), "a minor check is not asked");
    let (_, rewrite) = fake.call(2);
    assert!(rewrite.contains("Guidance: Say the result wanted. Claude reads never as absolute."));
    assert!(rewrite.contains("- no_done: Does it lack"));
    assert!(rewrite.contains("Also fix any of these that the prompt has:\n- force_words:"));
    assert!(
        !rewrite.contains("- tier:"),
        "advice is not for the improver"
    );

    let checked = record(&fake, "1");
    assert_eq!(checked["purpose"], "system-1");
    assert_eq!(checked["label"], "does the prompt need rewriting?");
    let improved = record(&fake, "2");
    assert_eq!(improved["purpose"], "prompt-improve");
    assert!(improved["prompt"].as_str().expect("prompt").contains(VAGUE));
    assert!(
        improved["final_message"]
            .as_str()
            .expect("answer")
            .contains("its benchmark")
    );
}

#[test]
fn a_prompt_with_no_major_finding_goes_through_unchanged_after_one_call() {
    let fake = fitting();
    // The model's own yes is overruled: only a major finding improves.
    answers(&fake, &["tier"], true, IMPROVED);

    let assert = fake
        .super_code(&["prompt", "--vendor", "claude", VAGUE])
        .assert()
        .success();

    let output = assert.get_output();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("{VAGUE}\n")
    );
    assert!(stderr_of(output).starts_with(
        "note: improve=no for claude/(default)/- (tier): the prompt goes through unchanged (run 1)\n"
    ));
    assert_eq!(fake.calls(), 1);
}

#[test]
fn a_rewrite_that_drops_a_path_is_thrown_away() {
    let fake = fitting();
    answers(
        &fake,
        &["no_done"],
        true,
        "Make the parser faster. Done when it is.",
    );

    let assert = fake
        .super_code(&["prompt", "--vendor", "claude", VAGUE])
        .assert()
        .success();

    let output = assert.get_output();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("{VAGUE}\n")
    );
    assert!(stderr_of(output).contains("thrown away because it drops `src/parse.rs`"));
}

#[test]
fn a_rewrite_with_the_same_words_is_not_called_improved() {
    let fake = fitting();
    answers(&fake, &["no_done"], true, &format!("  {VAGUE}\n"));

    let assert = fake
        .super_code(&["prompt", "--vendor", "claude", VAGUE])
        .assert()
        .success();

    let output = assert.get_output();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("{VAGUE}\n")
    );
    assert!(stderr_of(output).contains("the improver left the prompt as it was"));
}

#[test]
fn a_vendor_with_no_notes_is_checked_with_the_default_layers_only() {
    let fake = fitting();
    answers(&fake, &[], false, "");

    let assert = fake
        .super_code(&["prompt", "--vendor", "cursor", VAGUE])
        .assert()
        .success();

    let output = assert.get_output();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("{VAGUE}\n")
    );
    assert_eq!(
        stderr_of(output),
        "note: improve=no for default (no finding): the prompt goes through unchanged (run 1)\n"
    );
    let (_, check) = fake.call(1);
    assert!(check.contains("- no_done (major)"));
    // Nothing is appended for a harness nothing is known about.
    fake.set("stdout", &claude_stream("done"));
    fake.write_config(
        "default",
        "ask-cursor: { vendor: cursor, model: gpt-5.4-low, effort: low }\n",
    );
    fake.install("cursor-agent");
    fake.super_code(&["run", "--purpose", "ask-cursor", "Add a test."])
        .assert()
        .success();
    let args = fake.args().expect("cursor ran");
    assert!(args.contains(&"Add a test.".to_owned()), "{args:?}");
}

#[test]
fn a_failed_check_leaves_the_prompt_unchanged_and_says_why() {
    let fake = fitting();
    fake.set("stdout", "");
    fake.set("exit", "1");

    let assert = fake
        .super_code(&["prompt", "--vendor", "claude", VAGUE])
        .assert()
        .success();

    let output = assert.get_output();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("{VAGUE}\n")
    );
    assert!(stderr_of(output).starts_with("note: the prompt check failed"));
}

#[test]
fn the_notes_file_is_written_when_missing_and_never_overwritten() {
    let fake = fitting();
    let notes = fake.config_path("prompt");
    fs::remove_file(&notes).expect("remove notes");

    let assert = fake
        .super_code(&["prompt", "--vendor", "cursor", "x"])
        .assert()
        .success();

    assert!(stderr_of(assert.get_output()).starts_with("note: wrote "));
    let written = fs::read_to_string(&notes).expect("written");
    assert!(written.contains("claude-fable-5-2:"), "the built-in notes");
    fs::write(&notes, NOTES).expect("edit notes");
    let assert = fake
        .super_code(&["prompt", "--vendor", "cursor", "x"])
        .assert()
        .success();
    assert!(!stderr_of(assert.get_output()).contains("wrote"));
    assert_eq!(fs::read_to_string(&notes).expect("kept"), NOTES);
    // The notes file is no config of purposes.
    let listed = fake.stdout_of(&["config", "list"]);
    assert!(!listed.contains("config=prompt"), "{listed}");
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
