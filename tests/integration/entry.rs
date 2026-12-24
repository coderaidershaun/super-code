//! Provides tests of fitting requests and handing them to a lead, to support
//! job startup so that checks and rewrites leave an accurate record.

mod interruptions;

use crate::support::streams::claude_stream;
use crate::support::{Fake, assert_has, events, fitted_run, only, stderr_of};
use serde_json::json;
use std::fs;

const CONFIG: &str = "\
system-1: { vendor: claude, model: haiku, effort: low }
prompt-improve: { vendor: claude, model: sonnet, effort: medium }
code-lead: { vendor: claude, model: opus, effort: high, skills: [code-essentials-kit] }
ask-claude: { vendor: claude, model: haiku, effort: low }
opus: { vendor: claude, model: opus, effort: medium }
sonnet: { vendor: claude, model: sonnet, effort: medium }
cursor: { vendor: cursor, model: gpt-5.4-medium, effort: medium }
";

const NOTES: &str = "\
texts: {stop: Stop when the tests pass. Report what you ran.}
default:
  base:
    guide: Say the result wanted.
    checks:
      no_done: [major, Does it lack a way to tell it is done?]
      force_words: [minor, Does it use capitals for force?]
      tier: [advice, Is the model too small for this?]
vendors:
  claude:
    aliases: { haiku: claude-haiku-5-5, opus: claude-opus-5-5 }
    base: { guide: Claude reads never as absolute. }
    models:
      claude-opus-5-5: {}
      claude-haiku-5-5: {effort: {low: {append: [stop]}}}
";

const VAGUE: &str = "Make src/parse.rs faster.";
const IMPROVED: &str = "Make src/parse.rs faster. Done when its benchmark shows a lower time.";

fn fitting(reasons: &[&str], prompt: &str) -> Fake {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.install("cursor-agent");
    fake.install_super_skills();
    fake.write_config("default", CONFIG);
    fake.write_config("prompt", NOTES);
    let check = json!({"improve": !reasons.is_empty(), "reasons": reasons});
    let rewrite = json!({"prompt": prompt, "changes": ["named the check"], "unresolved": []});
    fake.set("stdout-1", &claude_stream(&check.to_string()));
    fake.set("stdout-2", &claude_stream(&rewrite.to_string()));
    fake
}

#[test]
fn a_major_finding_rewrites_the_prompt_and_preserves_both_texts() {
    let fake = fitting(&["no_done", "tier"], IMPROVED);
    let (given, note) = fitted_run(&fake, "opus", VAGUE);
    assert_eq!(given.as_deref(), Some(IMPROVED));
    assert!(note.starts_with("note: improve=yes for claude/claude-opus-5-5/medium (no_done, tier): prompt improved (runs 1 and 2)\n"));
    assert!(note.contains("advice: tier: Is the model too small for this?"));
    let check = fake.call(1).1;
    assert!(check.contains("- no_done (major): Does it lack a way to tell it is done?"));
    assert!(check.contains(&format!("<prompt>\n{VAGUE}\n</prompt>")));
    assert!(!check.contains("force_words"));
    let rewrite = fake.call(2).1;
    assert!(rewrite.contains("Guidance: Say the result wanted. Claude reads never as absolute."));
    assert!(rewrite.contains("- no_done: Does it lack"));
    assert!(rewrite.contains("Also fix any of these that the prompt has:\n- force_words:"));
    assert!(!rewrite.contains("- tier:"));
    let checked = fake.record("1");
    let improved = fake.record("2");
    assert_eq!(checked["purpose"], "system-1");
    assert_eq!(checked["label"], "does the prompt need rewriting?");
    assert_eq!(improved["purpose"], "prompt-improve");
    assert!(improved["prompt"].as_str().unwrap().contains(VAGUE));
    let answer = &improved["final_message"];
    assert!(answer.as_str().unwrap().contains(IMPROVED));
    assert_eq!(fake.calls(), 3);
    assert_eq!(fake.stdin(), IMPROVED);
    let stream = events(&fake.stdout_of(&["show", "3", "--events"]));
    let fit = &only(&stream, "started")["prompt_fit"];
    assert_eq!(fit["how"], "improved");
    assert_eq!(fit["check_run"], 1);
    assert_eq!(fit["improve_run"], 2);
}

#[test]
fn a_failed_check_advice_or_an_unsafe_rewrite_keeps_the_original() {
    let advice = "note: improve=no for claude/(default)/medium (tier): the prompt goes through unchanged (run 1)\n";
    let dropped = "thrown away because it drops `src/parse.rs`";
    let unchanged = "the improver left the prompt as it was";
    let failed = fitting(&[], "");
    failed.set("stdout-1", "");
    failed.set("exit", "1");
    let rewrite = |text| fitting(&["no_done"], text);
    for (fake, reason, calls) in [
        (failed, "note: the prompt check failed", 2),
        (fitting(&["tier"], IMPROVED), advice, 2),
        (rewrite("Make the parser faster."), dropped, 3),
        (rewrite("  Make src/parse.rs faster.\n"), unchanged, 3),
    ] {
        let (given, note) = fitted_run(&fake, "sonnet", VAGUE);
        assert_eq!(given.as_deref(), Some(VAGUE));
        assert!(note.contains(reason), "{note}");
        assert_eq!(fake.calls(), calls);
    }
}

#[test]
fn prompt_notes_are_created_once_and_a_vendor_without_notes_uses_defaults() {
    let fake = fitting(&[], "");
    let (given, note) = fitted_run(&fake, "cursor", VAGUE);
    assert_eq!(given.as_deref(), Some(VAGUE));
    let expected =
        "note: improve=no for default (no finding): the prompt goes through unchanged (run 1)\n";
    assert_eq!(note, expected);
    assert!(fake.call(1).1.contains("- no_done (major)"));
    fake.stdout_of(&["run", "--purpose", "cursor", "Add a test."]);
    assert!(fake.args().unwrap().contains(&"Add a test.".to_owned()));
    let fake = fitting(&[], "");
    let notes = ".super-code/config-prompt.yaml";
    fs::remove_file(fake.project_file(notes)).unwrap();
    let run = || fitted_run(&fake, "cursor", VAGUE).1;
    assert!(run().starts_with("note: wrote "));
    assert!(fake.read(notes).contains("claude-fable-5-2:"));
    fake.write(notes, NOTES);
    assert!(!run().contains("wrote"));
    assert_eq!(fake.read(notes), NOTES);
    let configs = fake.stdout_of(&["config", "list"]);
    assert!(!configs.contains("config=prompt"));
}

#[test]
fn fixed_notes_are_appended_once_unless_disabled_and_tiers_resolve_skills() {
    let fake = fitting(&[], "");
    let start = |args: &[&str]| only(&events(&fake.stdout_of(args)), "started").clone();
    let ask = ["run", "--purpose", "ask-claude"];
    let add = "Add a test.";
    let first = start(&[&ask[..], &[add]].concat());
    let fit = json!({"how":"appended","resolved":"claude/claude-haiku-5-5/low","texts":1});
    assert_eq!(first["prompt_fit"], fit);
    let stop = "Stop when the tests pass. Report what you ran.";
    assert_eq!(fake.stdin(), format!("{add}\n\n{stop}"));
    assert_eq!(fake.calls(), 1);
    let existing = "Stop when the tests pass. Then go.";
    start(&[&ask[..], &[existing]].concat());
    assert_eq!(fake.stdin(), existing);
    let none = start(&[&ask[..], &["--fit-prompt", "none", add]].concat());
    assert_eq!(fake.stdin(), add);
    assert!(none.get("prompt_fit").is_none());

    let small = "tier-small: { vendor: claude, model: haiku, effort: low, skills: [code-essentials-kit] }\n";
    fake.write_config("default", small);
    let skills = |name| ["run", "--tier", "small", "--skills", name, add];
    let first = start(&skills("test-tdd"));
    assert_eq!(first["purpose"], "tier-small");
    assert_eq!(first["model"], "haiku");
    assert_eq!(first["skills"], json!(["test-tdd"]));
    let challenger = "tier-challenger: { vendor: claude, model: opus, effort: high }";
    let challenger_run = || start(&["run", "--tier", "challenger", "Review it."]);
    let fallback = challenger_run();
    assert_eq!(fallback["purpose"], "tier-frontier");
    assert_eq!(fallback["model"], "fable");
    fake.write_config("default", &format!("{small}{challenger}"));
    let explicit = challenger_run();
    assert_eq!(explicit["purpose"], "tier-challenger");
    assert_eq!(explicit["model"], "opus");
    fake.rejects(&skills("a,b,c,d"), "--skills names 4 skills; at most 3");
    let missing = "does not hold the skill `code-magic`";
    fake.rejects(&skills("code-magic"), missing);
}

#[test]
fn a_leads_real_session_is_visible_without_inventing_a_run_number() {
    use super_code::commands::watch::{Node, data::WatchData};
    use super_code::store::{Store, place};
    for (vendor, host_id, explicit, expected) in [
        ("codex", "outer-thread", None, Some("outer-thread")),
        ("agy", "conversation", None, Some("conversation")),
        ("claude", "claude-id", None, Some("claude-id")),
        (
            "agy",
            "conversation",
            Some("explicit-id"),
            Some("explicit-id"),
        ),
        ("claude", "claude-id", Some("override"), Some("override")),
        ("claude", "", None, None),
        ("codex", "two\nlines", None, None),
    ] {
        let fake = fitting(&[], "");
        let mut start = fake.super_code(&["start", "--vendor", vendor]);
        let variable = match vendor {
            "claude" => "CLAUDE_CODE_SESSION_ID",
            "agy" => "ANTIGRAVITY_CONVERSATION_ID",
            _ => "CODEX_THREAD_ID",
        };
        start
            .env("CODEX_THREAD_ID", "outer-thread")
            .env(variable, host_id);
        if let Some(id) = explicit {
            start.args(["--session-id", id]);
        }
        start.arg("Do the work.").assert().success();
        let history = events(&fake.stdout_of(&["sessions", "1", "--include-lead"]));
        let lead = &history[0];
        assert_eq!(lead["role"], "lead");
        assert!(lead["run"].is_null());
        assert_eq!(lead["vendor"], vendor);
        assert_eq!(lead["session_id"].as_str(), expected);
        assert_eq!(history[1..], events(&fake.stdout_of(&["sessions", "1"])));
        let place = place::locate(
            &fake.project_file(".super-code"),
            None,
            Some(&fake.path("store")),
        )
        .unwrap();
        let data = WatchData::load(&Store::open(place).unwrap()).unwrap();
        let facts = data.facts(&Node::Lead("1".to_owned()));
        let shown = facts
            .iter()
            .find(|(label, _)| *label == "session")
            .map(|(_, s)| s.as_str());
        assert_eq!(shown, expected);
        // Jobs from the previous schema have the file alone.
        fake.query::<String>("UPDATE job SET lead = NULL WHERE id = '1' RETURNING id");
        assert_eq!(
            events(&fake.stdout_of(&["sessions", "1", "--include-lead"])),
            history
        );
    }
}

#[test]
fn start_resolves_the_lead_and_saves_only_the_requests_it_used() {
    let request = "Add a --json flag to show.";
    let fake = fitting(&[], "");
    let mut start = fake.super_code(&["start"]);
    start.env("CLAUDECODE", "1").env("CLAUDE_EFFORT", "low");
    let result = start.write_stdin(format!("{request}\n")).assert().success();
    let out = result.get_output();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.starts_with("Before you start, read each of these skill files"));
    assert!(text.contains("/skills-store/abc123def456/code-essentials-kit/SKILL.md"));
    assert!(text.ends_with(&format!("Job folder: .super-code/jobs/1\n\n{request}\n")));
    assert!(stderr_of(out).contains("improve=no for claude/claude-opus-5-5/low"));
    assert_eq!(fake.read_job("prompt.md"), format!("{request}\n"));
    assert!(!fake.job_file("improved.md").exists());
    assert!(!fake.job_file("config-created.txt").exists());
    let check = fake.record("1");
    assert_eq!(check["label"], "does the request need rewriting?");
    assert_eq!(check["job"], "1");

    let improved = format!("{request} Done when it prints JSON.");
    let fake = fitting(&["no_done"], &improved);
    let args = ["start", "--vendor", "claude", request];
    let mut cmd = fake.super_code(&args);
    cmd.env("CLAUDE_CODE_SESSION_ATTENDED", "0");
    let line = "Job folder: .super-code/jobs/1\nNo person is present in this session.";
    assert!(crate::support::stdout(cmd).ends_with(&format!("{line}\n\n{improved}\n")));
    assert_eq!(fake.git("symbolic-ref HEAD"), "refs/heads/main\n");
    assert_eq!(fake.git("branch --list"), "");
    assert_eq!(fake.read_job("improved.md").trim_end(), improved);
    assert_eq!(fake.read_job("prompt.md").trim_end(), request);
    let broken = CONFIG.replace("code-essentials-kit", "code-magic");
    fake.write_config("default", &broken);
    let refused = fake.refused(&args, 1);
    let reason = "no job was started: super-skills does not hold the skill `code-magic`";
    let fix = "install or update `super-skills`, then give the request again";
    assert_has(&refused, &[reason, fix]);
    let next = fake.project_file(".super-code/jobs/2");
    assert!(!next.exists());
    fs::remove_file(fake.config_path("default")).unwrap();
    fake.stdout_of(&["start", "--vendor", "cursor", "next"]);
    assert!(next.join("prompt.md").is_file() && next.join("config-created.txt").is_file());
    let no = claude_stream(r#"{"improve":false,"reasons":[]}"#);
    fake.set("stdout", &no);
    let mut nested = fake.super_code(&["start", "do it"]);
    nested.envs([("CLAUDECODE", "1"), ("CODEX_THREAD_ID", "thread")]);
    let out = nested.assert().success();
    assert!(stderr_of(out.get_output()).contains("improve=no for default"));
    fake.rejects(&["start", "do it"], "pass --vendor claude, codex or agy");
}

#[test]
fn a_standalone_agent_record_reserves_its_job_number_without_a_folder() {
    for database in [
        None,
        crate::support::database::server().map(|s| s.new_database("reserved_jobs")),
    ] {
        crate::support::database::record_new_fakes_in(database.as_deref());
        let fake = fitting(&[], "");
        crate::support::database::record_new_fakes_in(None);
        fake.super_code(&["run", "--purpose", "ask-claude", "work"])
            .env("SUPER_CODE_JOB", "1")
            .assert()
            .success();
        fake.set(
            "stdout-2",
            &claude_stream(r#"{"improve":false,"reasons":[]}"#),
        );
        let start = fake.stdout_of(&["start", "--vendor", "claude", "New job."]);
        assert!(start.contains(".super-code/jobs/2"), "{start}");
        assert!(!fake.project_file(".super-code/jobs/1").exists());
        assert_eq!(fake.record("1")["job"], "1");
        assert_eq!(fake.record("2")["job"], "2");
    }
}

#[test]
fn a_missing_local_job_folder_never_reassigns_its_recorded_sessions() {
    for database in [
        None,
        crate::support::database::server().map(|s| s.new_database("archived_jobs")),
    ] {
        crate::support::database::record_new_fakes_in(database.as_deref());
        let fake = fitting(&[], "");
        crate::support::database::record_new_fakes_in(None);
        let start = |text| {
            fake.stdout_of(&[
                "start",
                "--vendor",
                "claude",
                "--session-id",
                "host-one",
                text,
            ])
        };
        start("First request.");
        let all = || events(&fake.stdout_of(&["sessions", "1", "--include-lead"]));
        let lead_and_agents = all();
        assert_eq!(lead_and_agents[0]["session_id"], "host-one");
        let first = fake.stdout_of(&["sessions", "1"]);
        assert_eq!(events(&first).len(), 1);
        fs::rename(
            fake.project_file(".super-code/jobs/1"),
            fake.path("archive"),
        )
        .unwrap();
        fake.set(
            "stdout-2",
            &claude_stream(r#"{"improve":false,"reasons":[]}"#),
        );
        let second = start("Second request.");
        assert!(second.contains(".super-code/jobs/2"), "{second}");
        assert_eq!(fake.stdout_of(&["sessions", "1"]), first);
        assert_eq!(all(), lead_and_agents);
        assert_eq!(fake.record("2")["job"], "2");
    }
}

#[test]
fn installed_entry_recovers_only_the_exact_control_without_fitting_or_allocating_again() {
    let fake = fitting(&[], "");
    let start = &["start", "--from-skill", "--vendor", "claude"];
    fake.super_code(start)
        .write_stdin("Build the app\n")
        .assert()
        .success();
    let snapshot = fake.stdout_of(&["resume", "1"]);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&snapshot).unwrap()["stage"],
        "brief"
    );
    fake.super_code(start)
        .write_stdin("resume 1\n")
        .assert()
        .success()
        .stdout(snapshot);
    fake.rejects(&["start", "--from-skill", "resume 7"], "no such job");
    assert_eq!(fake.calls(), 1);
    assert!(!fake.project_file(".super-code/jobs/2").exists());
    for (command, text) in [
        (start.as_slice(), "resume 1 second after pause"),
        (["start", "--vendor", "claude"].as_slice(), "resume 1"),
    ] {
        fake.super_code(command).arg(text).assert().success();
    }
    assert_eq!(fake.read(".super-code/jobs/3/prompt.md"), "resume 1\n");
}
