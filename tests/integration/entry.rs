//! Provides the tests of the way into a job — `run` fits a prompt to the
//! model that receives it, and `start` fits the request to the lead and makes a job
//! folder — to support a first request a person makes with one command so that each
//! step says what it did and changes nothing it should not.

use std::fs;

use serde_json::json;

use crate::support::streams::claude_stream;
use crate::support::{Fake, events, fitted_run, only, stderr_of};

/// system-1 and prompt-improve on the fake `claude`, the lead with one skill,
/// and one purpose to run.
const CONFIG: &str = "\
system-1: { vendor: claude, model: haiku, effort: low }
prompt-improve: { vendor: claude, model: sonnet, effort: medium }
code-lead: { vendor: claude, model: opus, effort: high, skills: [code-essentials-kit] }
ask-claude: { vendor: claude, model: haiku, effort: low }
freehand: { vendor: claude, model: haiku, effort: low }
";

/// Small notes with one check of each severity and one fixed text, which
/// only Haiku at low effort is given.
const NOTES: &str = "\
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

fn fitting() -> Fake {
    let fake = Fake::without_vendor();
    fake.install("claude");
    fake.install_super_skills();
    fake.write_config("default", CONFIG);
    fake.write_config("prompt", NOTES);
    fake
}

/// The fake answers the check with these reasons, and the improver with `prompt`.
fn answers(fake: &Fake, reasons: &[&str], improve: bool, prompt: &str) {
    let check = json!({"improve": improve, "reasons": reasons});
    fake.set("stdout-1", &claude_stream(&check.to_string()));
    let rewrite = json!({"prompt": prompt, "changes": ["named the check"], "unresolved": []});
    fake.set("stdout-2", &claude_stream(&rewrite.to_string()));
    fake.set("stdout", &claude_stream(r#"{"done":true}"#));
}

/// The prompt `run --fit-prompt improve` gave a purpose of `vendor` and `model`
/// for VAGUE, with a newline, and its note.
fn prompted(fake: &Fake, vendor: &str, model: &str) -> (String, String) {
    fake.write_config(
        "default",
        &format!("{CONFIG}ask: {{ vendor: {vendor}, model: {model}, effort: medium }}\n"),
    );
    if vendor == "cursor" {
        fake.install("cursor-agent");
    }
    let (given, stderr) = fitted_run(fake, "ask", VAGUE);
    (format!("{}\n", given.unwrap_or_default()), stderr)
}

#[test]
fn a_prompt_is_fitted_to_the_model_that_receives_it_and_start_hands_the_lead_its_job() {
    // A major finding: the prompt is improved, and both texts are recorded.
    let fake = fitting();
    answers(&fake, &["no_done", "tier"], true, IMPROVED);
    let (stdout, stderr) = prompted(&fake, "claude", "opus");
    assert_eq!(stdout, format!("{IMPROVED}\n"), "the improved prompt");
    assert!(
        stderr.starts_with(
            "note: improve=yes for claude/claude-opus-5-5/medium (no_done, tier): prompt improved (runs 1 and 2)\n"
        ) && stderr.contains("advice: tier: Is the model too small for this?"),
        "the note and the advice: {stderr}"
    );
    let (_, check) = fake.call(1);
    assert!(
        check.contains("- no_done (major): Does it lack a way to tell it is done?")
            && check.contains(&format!("<prompt>\n{VAGUE}\n</prompt>"))
            && !check.contains("force_words"),
        "the check asks the major and advice checks, not the minor:\n{check}"
    );
    let (_, rewrite) = fake.call(2);
    assert!(
        rewrite.contains("Guidance: Say the result wanted. Claude reads never as absolute.")
            && rewrite.contains("- no_done: Does it lack")
            && rewrite.contains("Also fix any of these that the prompt has:\n- force_words:")
            && !rewrite.contains("- tier:"),
        "the rewrite gets the guide, the finding and the minor checks, not the advice:\n{rewrite}"
    );
    let checked = fake.record("1");
    let improved = fake.record("2");
    assert_eq!(
        (&checked["purpose"], &checked["label"], &improved["purpose"]),
        (
            &json!("system-1"),
            &json!("does the prompt need rewriting?"),
            &json!("prompt-improve")
        ),
        "the check and the rewrite are runs"
    );
    assert!(
        improved["prompt"].as_str().expect("prompt").contains(VAGUE)
            && improved["final_message"]
                .as_str()
                .expect("answer")
                .contains("its benchmark"),
        "the rewrite's run holds both texts"
    );

    // No major finding: unchanged after one call, the model's own yes overruled.
    let fake = fitting();
    answers(&fake, &["tier"], true, IMPROVED);
    let (stdout, stderr) = prompted(&fake, "claude", "sonnet");
    assert_eq!(stdout, format!("{VAGUE}\n"), "an unchanged prompt");
    assert!(
        stderr.starts_with(
            "note: improve=no for claude/(default)/medium (tier): the prompt goes through unchanged (run 1)\n"
        ),
        "no major finding: {stderr}"
    );
    assert_eq!(
        fake.calls(),
        2,
        "the check and the run: no rewrite is asked"
    );

    // A rewrite that drops a path, or that has the same words, is not kept.
    for (rewrite, said) in [
        (
            "Make the parser faster. Done when it is.",
            "thrown away because it drops `src/parse.rs`",
        ),
        (
            "  Make src/parse.rs faster.\n",
            "the improver left the prompt as it was",
        ),
    ] {
        let fake = fitting();
        answers(&fake, &["no_done"], true, rewrite);
        let (stdout, stderr) = prompted(&fake, "claude", "sonnet");
        assert!(
            stdout == format!("{VAGUE}\n") && stderr.contains(said),
            "{rewrite}: {stderr}"
        );
    }

    // A failed check leaves the prompt unchanged and says why.
    let fake = fitting();
    fake.set("stdout", "");
    fake.set("exit", "1");
    let (stdout, stderr) = prompted(&fake, "claude", "sonnet");
    assert!(
        stdout == format!("{VAGUE}\n") && stderr.starts_with("note: the prompt check failed"),
        "a failed check: {stderr}"
    );

    // A vendor with no notes is checked with the default layers, and gets nothing appended.
    let fake = fitting();
    answers(&fake, &[], false, "");
    let (stdout, stderr) = prompted(&fake, "cursor", "gpt-5.4-medium");
    assert_eq!(
        (stdout.as_str(), stderr.as_str()),
        (
            &*format!("{VAGUE}\n"),
            "note: improve=no for default (no finding): the prompt goes through unchanged (run 1)\n"
        ),
        "a vendor with no notes"
    );
    assert!(
        fake.call(1).1.contains("- no_done (major)"),
        "the default layers are asked"
    );
    fake.set("stdout", &claude_stream("done"));
    fake.write_config(
        "default",
        "ask-cursor: { vendor: cursor, model: gpt-5.4-low, effort: low }\n",
    );
    fake.install("cursor-agent");
    fake.stdout_of(&["run", "--purpose", "ask-cursor", "Add a test."]);
    assert!(
        fake.args()
            .expect("cursor ran")
            .contains(&"Add a test.".to_owned()),
        "nothing is appended for a harness nothing is known about"
    );

    // `run` appends the model's fixed text once, by no model call, and records it.
    let fake = fitting();
    fake.set("stdout", &claude_stream("done"));
    let stream = fake.stdout_of(&["run", "--purpose", "ask-claude", "Add a test."]);
    assert_eq!(
        fake.stdin(),
        "Add a test.\n\nStop when the tests pass. Report what you ran.",
        "the text is appended"
    );
    assert_eq!(
        only(&events(&stream), "started")["prompt_fit"],
        json!({"how": "appended", "resolved": "claude/claude-haiku-5-5/low", "texts": 1}),
        "the started event records the fit"
    );
    assert_eq!(fake.calls(), 1, "no model call to fit the prompt");
    fake.stdout_of(&[
        "run",
        "--purpose",
        "ask-claude",
        "Stop when the tests pass. Then go.",
    ]);
    assert_eq!(
        fake.stdin(),
        "Stop when the tests pass. Then go.",
        "a text the prompt holds is not added twice"
    );
    let stream = fake.stdout_of(&[
        "run",
        "--purpose",
        "ask-claude",
        "--fit-prompt",
        "none",
        "Add a test.",
    ]);
    assert!(
        fake.stdin() == "Add a test."
            && only(&events(&stream), "started")
                .get("prompt_fit")
                .is_none(),
        "--fit-prompt none fits nothing"
    );
    // A tier runs its model with the skills given, and refuses too many or unknown ones.
    fake.install_super_skills();
    fake.write_config(
        "default",
        "tier-small: { vendor: claude, model: haiku, effort: low, skills: [code-essentials-kit] }\n",
    );
    let stream = fake.stdout_of(&[
        "run",
        "--tier",
        "small",
        "--skills",
        "test-tdd",
        "Add a test.",
    ]);
    let started = only(&events(&stream), "started").clone();
    assert_eq!(
        (&started["purpose"], &started["model"], &started["skills"]),
        (
            &serde_json::json!("tier-small"),
            &serde_json::json!("haiku"),
            &serde_json::json!(["test-tdd"])
        ),
        "a tier runs its model with the skills given in place of the purpose's"
    );
    // The challenger runs on tier-frontier until a config names tier-challenger.
    let purpose_of = |fake: &Fake| {
        let stream = fake.stdout_of(&["run", "--tier", "challenger", "Review it."]);
        let started = only(&events(&stream), "started").clone();
        (started["purpose"].clone(), started["model"].clone())
    };
    assert_eq!(
        purpose_of(&fake),
        (
            serde_json::json!("tier-frontier"),
            serde_json::json!("fable")
        ),
        "a challenger with no tier of its own runs as frontier"
    );
    fake.write_config(
        "default",
        "tier-small: { vendor: claude, model: haiku, effort: low, skills: [code-essentials-kit] }\n\
         tier-challenger: { vendor: claude, model: opus, effort: high }\n",
    );
    assert_eq!(
        purpose_of(&fake),
        (
            serde_json::json!("tier-challenger"),
            serde_json::json!("opus")
        ),
        "a challenger named in the config runs on its own model"
    );
    let too_many = fake.refused(&["run", "--tier", "small", "--skills", "a,b,c,d", "x"], 1);
    assert!(
        too_many.contains("--skills names 4 skills; at most 3"),
        "too many skills: {too_many}"
    );
    let unknown = fake.refused(
        &["run", "--tier", "small", "--skills", "code-magic", "x"],
        1,
    );
    assert!(
        unknown.contains("does not hold the skill `code-magic`"),
        "an unknown skill: {unknown}"
    );

    // `run --fit-prompt improve` checks, rewrites, then runs the rewritten prompt.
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
    let fit = only(&events(&stream), "started")["prompt_fit"].clone();
    assert!(
        fake.calls() == 3 && fake.stdin() == IMPROVED,
        "the rewritten prompt is run after the check and the rewrite"
    );
    assert_eq!(
        (&fit["how"], &fit["check_run"], &fit["improve_run"]),
        (&json!("improved"), &json!(1), &json!(2)),
        "the started event names the check and the rewrite"
    );

    // The notes file is written when missing and never overwritten, and is no config.
    let fake = fitting();
    let notes = fake.config_path("prompt");
    fs::remove_file(&notes).expect("remove notes");
    answers(&fake, &[], false, "");
    let (_, stderr) = prompted(&fake, "cursor", "gpt-5.4-medium");
    assert!(
        stderr.starts_with("note: wrote "),
        "the notes are written: {stderr}"
    );
    assert!(
        fs::read_to_string(&notes)
            .expect("written")
            .contains("claude-fable-5-2:"),
        "the built-in notes"
    );
    fs::write(&notes, NOTES).expect("edit notes");
    let (_, stderr) = prompted(&fake, "cursor", "gpt-5.4-medium");
    assert!(
        !stderr.contains("wrote"),
        "edited notes are not written again: {stderr}"
    );
    assert_eq!(
        fs::read_to_string(&notes).expect("kept"),
        NOTES,
        "edited notes are kept"
    );
    assert!(
        !fake
            .stdout_of(&["config", "list"])
            .contains("config=prompt"),
        "the notes are no config"
    );

    // `start` in a Claude session fits the request and prints skills, job and task.
    let fake = fitting();
    answers(&fake, &[], false, "");
    let output = fake
        .super_code(&["start"])
        .env("CLAUDECODE", "1")
        .env("CLAUDE_EFFORT", "low")
        .write_stdin("Add a --json flag to show.\n")
        .output()
        .expect("start");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.starts_with("Before you start, read each of these skill files")
            && stdout.contains("/skills-store/abc123def456/code-essentials-kit/SKILL.md")
            && stdout.ends_with("Job folder: .super-code/jobs/1\n\nAdd a --json flag to show.\n"),
        "start prints the skills, the job folder and the request:\n{stdout}\n{}",
        stderr_of(&output)
    );
    // The model from the config, which names the same vendor; the effort from the session.
    assert!(
        stderr_of(&output).contains("improve=no for claude/claude-opus-5-5/low"),
        "the request is fitted to the lead: {}",
        stderr_of(&output)
    );
    let job = fake.project_file(".super-code/jobs/1");
    assert_eq!(
        fs::read_to_string(job.join("prompt.md")).expect("prompt"),
        "Add a --json flag to show.\n",
        "the job folder holds the request"
    );
    assert!(
        !job.join("improved.md").exists(),
        "an unimproved request has no improved copy"
    );
    assert!(
        !job.join("config-created.txt").exists(),
        "the job found the config there"
    );
    let check = fake.record("1");
    assert_eq!(
        (&check["label"], &check["job"]),
        (&json!("does the request need rewriting?"), &json!("1")),
        "the check of a job's request shows under the job"
    );

    // With no person present it says so and keeps the improved request.
    let fake = fitting();
    answers(
        &fake,
        &["no_done"],
        true,
        "Add a --json flag to show. Done when it prints JSON.",
    );
    let stdout = fake
        .super_code(&["start", "--vendor", "claude", "Add a --json flag to show."])
        .env("CLAUDE_CODE_SESSION_ATTENDED", "0")
        .output()
        .expect("start");
    assert!(
        String::from_utf8_lossy(&stdout.stdout).ends_with(
            "Job folder: .super-code/jobs/1\nNo person is present in this session.\n\n\
             Add a --json flag to show. Done when it prints JSON.\n"
        ),
        "start with no person present:\n{}",
        String::from_utf8_lossy(&stdout.stdout)
    );
    let second = fake.project_file(".super-code/jobs/1");
    assert!(
        second.join("improved.md").exists(),
        "the improved request is kept"
    );
    // A lead whose skills cannot be had starts no job, and the error names the fix.
    fake.write_config(
        "default",
        &CONFIG.replace("[code-essentials-kit]", "[code-magic]"),
    );
    let refused = fake.refused(&["start", "--vendor", "claude", "next"], 1);
    assert!(
        refused.contains("no job was started: super-skills does not hold the skill `code-magic`")
            && refused.contains("install or update `super-skills`, then give the request again")
            && !fake.project_file(".super-code/jobs/2").exists(),
        "a lead without its skills: {refused}"
    );
    // A job that finds no config writes the example and notes that it did.
    fs::remove_file(fake.config_path("default")).expect("no config");
    answers(&fake, &[], false, "");
    fake.super_code(&["start", "--vendor", "cursor", "next"])
        .assert()
        .success();
    let third = fake.project_file(".super-code/jobs/2");
    assert!(
        third.join("prompt.md").exists() && third.join("config-created.txt").is_file(),
        "a second job, for cursor, notes it created the config"
    );

    // Codex is found before a Claude session it runs inside; outside any session the vendor is asked for.
    fake.set(
        "stdout",
        &claude_stream(&json!({"improve": false, "reasons": []}).to_string()),
    );
    let output = fake
        .super_code(&["start", "do it"])
        .env("CLAUDECODE", "1")
        .env("CODEX_THREAD_ID", "thread")
        .output()
        .expect("start");
    assert!(
        stderr_of(&output).contains("improve=no for default"),
        "codex inside a claude session: {}",
        stderr_of(&output)
    );
    let outside = fake.refused(&["start", "do it"], 1);
    assert!(
        outside.contains("pass --vendor claude, codex or agy"),
        "start outside a session: {outside}"
    );
}
