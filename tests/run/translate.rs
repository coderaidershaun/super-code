//! Tests that `super-code run` turns vendor, model, effort, prompt and session
//! into each vendor's own headless, all-permissions command line.

use std::fs;

use crate::support::Fake;

const PROMPT: &str = "Reply with the single word ok";

/// The arguments the fake vendor got for `run_args`.
fn vendor_args(fake: &Fake, run_args: &[&str]) -> Vec<String> {
    fake.stdout_of(run_args);
    fake.args().expect("the vendor was started")
}

#[test]
fn claude_gets_print_mode_stream_json_and_bypass_with_the_prompt_on_stdin() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");

    let args = vendor_args(
        &fake,
        &[
            "run",
            "--purpose",
            "ask-claude",
            "--model",
            "haiku",
            "--effort",
            "low",
            PROMPT,
        ],
    );

    let expected = [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--dangerously-skip-permissions",
        "--model",
        "haiku",
        "--effort",
        "low",
    ];
    assert_eq!(args, expected);
    assert_eq!(fake.stdin(), PROMPT);
}

#[test]
fn claude_loses_the_variable_that_outranks_its_effort_flag() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");

    fake.super_code(&[
        "run",
        "--purpose",
        "ask-claude",
        "--model",
        "haiku",
        "--effort",
        "low",
        PROMPT,
    ])
    .env("CLAUDE_CODE_EFFORT_LEVEL", "max")
    .assert()
    .success();

    assert!(!fake.environment().contains("CLAUDE_CODE_EFFORT_LEVEL"));
}

#[test]
fn codex_gets_exec_json_bypass_and_the_effort_as_a_config_override() {
    let fake = Fake::replaying("codex", "codex_tool.jsonl");

    let args = vendor_args(
        &fake,
        &[
            "run",
            "--purpose",
            "ask-codex",
            "--model",
            "gpt-5.6-luna",
            "--effort",
            "xhigh",
            PROMPT,
        ],
    );

    let work = fake.work().display().to_string();
    let expected = [
        "exec",
        "--json",
        "--dangerously-bypass-approvals-and-sandbox",
        "--skip-git-repo-check",
        "-m",
        "gpt-5.6-luna",
        "-c",
        "model_reasoning_effort=\"xhigh\"",
        "-C",
        work.as_str(),
        "-",
    ];
    assert_eq!(args, expected);
    assert_eq!(fake.stdin(), PROMPT);
}

#[test]
fn agy_gets_the_prompt_attached_to_print_and_the_effort_beside_a_base_model() {
    let fake = Fake::replaying("agy", "agy_tool.jsonl");

    let args = vendor_args(
        &fake,
        &[
            "run",
            "--purpose",
            "ask-agy",
            "--model",
            "gemini-4-hydrogen",
            "--effort",
            "high",
            PROMPT,
        ],
    );

    let expected = [
        "--print=Reply with the single word ok",
        "--output-format",
        "stream-json",
        "--dangerously-skip-permissions",
        "--model",
        "gemini-4-hydrogen",
        "--effort",
        "high",
    ];
    assert_eq!(args, expected);
    assert_eq!(fake.stdin(), "");
}

#[test]
fn agy_gets_no_effort_flag_when_the_model_id_states_the_same_effort() {
    let fake = Fake::replaying("agy", "agy_tool.jsonl");

    let args = vendor_args(
        &fake,
        &[
            "run",
            "--purpose",
            "ask-agy",
            "--model",
            "gemini-4-hydrogen-low",
            "--effort",
            "low",
            PROMPT,
        ],
    );

    assert!(args.contains(&"gemini-4-hydrogen-low".to_owned()));
    assert!(!args.contains(&"--effort".to_owned()));
}

#[test]
fn cursor_gets_force_trust_and_workspace_and_takes_the_effort_from_the_model_id() {
    let fake = Fake::replaying("cursor-agent", "cursor_tool.jsonl");

    let args = vendor_args(
        &fake,
        &[
            "run",
            "--purpose",
            "ask-cursor",
            "--model",
            "gpt-5.4-high",
            "--effort",
            "high",
            PROMPT,
        ],
    );

    let work = fake.work().display().to_string();
    let expected = [
        "-p",
        "--output-format",
        "stream-json",
        "--force",
        "--trust",
        "--approve-mcps",
        "--sandbox",
        "disabled",
        "--workspace",
        work.as_str(),
        "--model",
        "gpt-5.4-high",
        "--",
        PROMPT,
    ];
    assert_eq!(args, expected);
}

#[test]
fn copilot_gets_prompt_json_output_allow_all_and_the_effort_flag() {
    let fake = Fake::replaying("copilot", "copilot_tool.jsonl");

    let args = vendor_args(
        &fake,
        &[
            "run",
            "--purpose",
            "ask-copilot",
            "--model",
            "claude-haiku-5.5",
            "--effort",
            "max",
            PROMPT,
        ],
    );

    let work = fake.work().display().to_string();
    let expected = [
        "--prompt=Reply with the single word ok",
        "--output-format=json",
        "--allow-all",
        "--no-ask-user",
        "--no-color",
        "-C",
        work.as_str(),
        "--model=claude-haiku-5.5",
        "--effort=max",
    ];
    assert_eq!(args, expected);
}

#[test]
fn the_working_directory_of_the_vendor_is_the_one_given() {
    let fake = Fake::replaying("codex", "codex_tool.jsonl");
    let elsewhere = fake.path("elsewhere");
    fs::create_dir(&elsewhere).expect("create folder");
    let elsewhere = fs::canonicalize(elsewhere).expect("canonical folder");

    let args = vendor_args(
        &fake,
        &[
            "run",
            "--purpose",
            "ask-codex",
            "--cwd",
            elsewhere.to_str().expect("utf8 path"),
            PROMPT,
        ],
    );

    assert!(args.contains(&elsewhere.display().to_string()));
    assert!(
        fake.environment()
            .contains(&format!("PWD={}", elsewhere.display()))
    );
}

#[test]
fn the_prompt_is_read_from_stdin_and_from_a_file() {
    let from_stdin = Fake::replaying("claude", "claude_tool.jsonl");
    from_stdin
        .super_code(&["run", "--purpose", "ask-claude"])
        .write_stdin("a prompt\non two lines")
        .assert()
        .success();
    assert_eq!(from_stdin.stdin(), "a prompt\non two lines");

    let from_file = Fake::replaying("claude", "claude_tool.jsonl");
    let file = from_file.path("prompt.md");
    fs::write(&file, "a prompt in a file").expect("write prompt");
    from_file.stdout_of(&[
        "run",
        "--purpose",
        "ask-claude",
        "--prompt-file",
        file.to_str().expect("utf8"),
    ]);
    assert_eq!(from_file.stdin(), "a prompt in a file");
}

#[test]
fn an_empty_prompt_starts_no_vendor() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");

    fake.super_code(&["run", "--purpose", "ask-claude"])
        .write_stdin("  \n")
        .assert()
        .failure();

    assert_eq!(fake.args(), None);
}

/// Runs once to record a session, then resumes that run and returns the
/// arguments of the second start.
fn resume_args(binary: &str, vendor: &str, model: &str, fixture: &str) -> Vec<String> {
    let fake = Fake::replaying(binary, fixture);
    fake.stdout_of(&[
        "run",
        "--purpose",
        &format!("ask-{vendor}"),
        "--model",
        model,
        "first",
    ]);
    fake.stdout_of(&["run", "--resume", "1", "second"]);
    fake.args().expect("the vendor was started")
}

fn follows(args: &[String], flag: &str, value: &str) -> bool {
    args.windows(2)
        .any(|pair| pair[0] == flag && pair[1] == value)
}

#[test]
fn resume_passes_each_vendor_its_own_session_flag_and_keeps_the_model() {
    let claude = resume_args("claude", "claude", "haiku", "claude_tool.jsonl");
    assert!(follows(
        &claude,
        "--resume",
        "00000000-0000-4000-8000-000000000101"
    ));
    assert!(follows(&claude, "--model", "haiku"));

    let codex = resume_args("codex", "codex", "gpt-5.6-luna", "codex_tool.jsonl");
    assert_eq!(&codex[..2], ["exec", "resume"]);
    assert_eq!(
        &codex[codex.len() - 2..],
        ["00000000-0000-4000-8000-000000000103", "-"]
    );
    assert!(!codex.contains(&"-C".to_owned()));

    let agy = resume_args("agy", "agy", "gemini-4-hydrogen", "agy_tool.jsonl");
    assert!(follows(
        &agy,
        "--conversation",
        "00000000-0000-4000-8000-000000000106"
    ));

    let cursor = resume_args("cursor-agent", "cursor", "gpt-5.4-low", "cursor_tool.jsonl");
    assert!(follows(
        &cursor,
        "--resume",
        "00000000-0000-4000-8000-000000000107"
    ));

    let copilot = resume_args("copilot", "copilot", "gpt-6-luna", "copilot_tool.jsonl");
    assert!(copilot.contains(&"--resume=00000000-0000-4000-8000-000000000109".to_owned()));
}

#[test]
fn resume_refuses_a_different_vendor_and_a_run_that_is_not_recorded() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.stdout_of(&["run", "--purpose", "ask-claude", "first"]);

    let other_vendor = fake
        .super_code(&["run", "--vendor", "codex", "--resume", "1", "second"])
        .assert()
        .failure();
    let missing = fake
        .super_code(&["run", "--resume", "99", "second"])
        .assert()
        .failure();

    let other_vendor = crate::support::stderr_of(other_vendor.get_output());
    assert!(
        other_vendor.contains("run 1 was made with claude"),
        "{other_vendor}"
    );
    let missing = crate::support::stderr_of(missing.get_output());
    assert!(missing.contains("run 99 is not in"), "{missing}");
}
