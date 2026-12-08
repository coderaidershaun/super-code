//! Tests of the entry flow: `super-code init` writes each vendor's `/super-code`
//! command and the codebase map, `super-code start` fits the request to the orchestrator and makes a job
//! folder, and `super-code orchestrators` prints only the list of labels.

use std::fs;

use serde_json::json;

use crate::decide::claude_stream;
use crate::fit::{NOTES, answers};
use crate::support::{Fake, stderr_of};

const CLAUDE_ENTRY: &str = ".claude/commands/super-code.md";
const AGENTS_ENTRY: &str = ".agents/skills/super-code/SKILL.md";

/// The lead's purpose names the fake `claude`, with one skill.
fn orchestrating() -> Fake {
    let fake = Fake::without_vendor();
    fake.install("claude");
    fake.install_super_skills();
    fake.write_config(
        "default",
        "system-1: { vendor: claude, model: haiku, effort: low }\n\
         prompt-improve: { vendor: claude, model: sonnet, effort: medium }\n\
         code-lead: { vendor: claude, model: opus, effort: high, skills: [code-essentials] }\n",
    );
    fake.write_config("prompt", NOTES);
    fake
}

#[test]
fn init_writes_one_file_for_claude_and_one_that_codex_and_agy_share() {
    let fake = Fake::without_vendor();

    let stdout = init(&fake, &[]);

    assert!(
        stdout.contains(
            "wrote path=.claude/commands/super-code.md vendors=claude\n\
             wrote path=.agents/skills/super-code/SKILL.md vendors=codex,agy\n"
        ),
        "{stdout}"
    );
    let claude = fs::read_to_string(fake.project_file(CLAUDE_ENTRY)).expect("claude file");
    assert!(claude.contains("```!\nsuper-code start --vendor claude <<'SUPER_CODE_REQUEST'\n$ARGUMENTS\nSUPER_CODE_REQUEST\n```"));
    let agents = fs::read_to_string(fake.project_file(AGENTS_ENTRY)).expect("skill file");
    assert!(agents.starts_with("---\nname: super-code\n"));
    assert!(claude.contains("SUPER_CODE_REQUEST\n```\n\nYou are the orchestrator"));
    assert!(agents.contains("outside the sandbox.\n\nYou are the orchestrator"));
    for text in [&claude, &agents] {
        assert!(text.contains("super-code orchestrators --brief-file <job folder>/brief.md"));
        assert!(text.contains("give them a choice they answer with one keystroke"));
        assert!(text.contains("Claude Code: AskUserQuestion; Codex: request_user_input"));
        assert!(
            text.contains("Do not ask the person to approve the brief, the build, or the result")
        );
        assert!(text.contains(
            "When the screen ends with \"To start:\", run `super-code packets start <N>`"
        ));
        assert!(!text.contains("has confirmed it"));
        assert!(text.contains(
            "Ask nothing after it: super-code commits the result onto their branch itself"
        ));
        assert!(text.contains(
            "The one time you come back to the person with a choice is a stopped request"
        ));
        assert!(!text.contains("whether to apply"));
    }
    assert!(
        init(&fake, &["--vendor", "agy"])
            .contains("unchanged path=.agents/skills/super-code/SKILL.md vendors=agy\n")
    );
}

#[test]
fn init_leaves_a_changed_file_unless_forced() {
    let fake = Fake::without_vendor();
    init(&fake, &["--vendor", "claude"]);
    let path = fake.project_file(CLAUDE_ENTRY);
    fs::write(&path, "my own command\n").expect("edit");

    let assert = fake.super_code(&["init"]).assert().failure();

    let output = assert.get_output();
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains("wrote path=.agents/skills/super-code/SKILL.md vendors=codex,agy\n")
    );
    assert!(
        stderr_of(output)
            .contains("may hold your changes: .claude/commands/super-code.md; pass --force")
    );
    assert_eq!(fs::read_to_string(&path).expect("kept"), "my own command\n");

    assert!(
        init(&fake, &["--vendor", "claude", "--force"])
            .contains("replaced path=.claude/commands/super-code.md vendors=claude\n")
    );
    assert!(
        fs::read_to_string(&path)
            .expect("replaced")
            .contains("super-code start")
    );
}

#[test]
fn init_refuses_a_vendor_with_no_entry_point() {
    let fake = Fake::without_vendor();

    let assert = fake
        .super_code(&["init", "--vendor", "cursor"])
        .assert()
        .failure();

    assert!(stderr_of(assert.get_output()).contains("no /super-code entry point for cursor"));
}

#[test]
fn start_in_a_claude_session_fits_the_request_and_prints_skills_job_and_task() {
    let fake = orchestrating();
    answers(&fake, &[], false, "");

    let assert = fake
        .super_code(&["start"])
        .env("CLAUDECODE", "1")
        .env("CLAUDE_EFFORT", "low")
        .write_stdin("Add a --json flag to show.\n")
        .assert()
        .success();

    let output = assert.get_output();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.starts_with("Before you start, read each of these skill files"),
        "{stdout}"
    );
    assert!(stdout.contains("/skills-store/abc123def456/code-essentials/SKILL.md"));
    assert!(
        stdout.ends_with("Job folder: .super-code/jobs/1\n\nAdd a --json flag to show.\n"),
        "{stdout}"
    );
    // Model from the config, which names the same vendor; effort from the session.
    assert!(stderr_of(output).contains("improve=no for claude/claude-opus-5-5/low"));
    let job = fake.project_file(".super-code/jobs/1");
    assert_eq!(
        fs::read_to_string(job.join("prompt.md")).expect("prompt"),
        "Add a --json flag to show.\n"
    );
    assert!(!job.join("improved.md").exists());
    let check: serde_json::Value =
        serde_json::from_str(&fake.stdout_of(&["show", "1", "--json"])).expect("json");
    assert_eq!(check["label"], "does the request need rewriting?");
    assert_eq!(
        check["job"], "1",
        "the check of a job's request shows under the job"
    );
}

#[test]
fn start_with_no_person_present_says_so_and_keeps_the_improved_request() {
    let fake = orchestrating();
    answers(
        &fake,
        &["no_done"],
        true,
        "Add a --json flag to show. Done when it prints JSON.",
    );

    let assert = fake
        .super_code(&["start", "--vendor", "claude", "Add a --json flag to show."])
        .env("CLAUDE_CODE_SESSION_ATTENDED", "0")
        .assert()
        .success();

    let stdout = String::from_utf8_lossy(&assert.get_output().stdout).into_owned();
    assert!(stdout.ends_with(
        "Job folder: .super-code/jobs/1\nNo person is present in this session.\n\n\
         Add a --json flag to show. Done when it prints JSON.\n"
    ));
    let job = fake.project_file(".super-code/jobs/1");
    assert!(job.join("improved.md").exists());
    fake.super_code(&["start", "--vendor", "cursor", "next"])
        .assert()
        .success();
    assert!(fake.project_file(".super-code/jobs/2/prompt.md").exists());
}

#[test]
fn start_finds_codex_before_a_claude_session_it_runs_inside() {
    let fake = orchestrating();
    answers(&fake, &[], false, "");

    let assert = fake
        .super_code(&["start", "do it"])
        .env("CLAUDECODE", "1")
        .env("CODEX_THREAD_ID", "thread")
        .assert()
        .success();

    // The test notes hold no codex entry, so codex gets the default layers.
    assert!(stderr_of(assert.get_output()).contains("improve=no for default"));
}

#[test]
fn start_outside_any_session_asks_for_the_vendor() {
    let fake = orchestrating();

    let assert = fake.super_code(&["start", "do it"]).assert().failure();

    assert!(stderr_of(assert.get_output()).contains("pass --vendor claude, codex or agy"));
}

fn orchestrators(fake: &Fake, answer: &serde_json::Value) -> std::process::Output {
    fake.set("stdout", &claude_stream(&answer.to_string()));
    let assert = fake
        .super_code(&["orchestrators", "A brief of two features."])
        .assert();
    assert.get_output().clone()
}

#[test]
fn orchestrators_prints_one_label_per_line_and_nothing_else() {
    let fake = orchestrating();
    let answer = json!({"orchestrators": [{"label": "Billing export"}, {"label": "Search"}]});

    let output = orchestrators(&fake, &answer);

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "label=\"Billing export\"\nlabel=Search\n"
    );
    let (args, stdin) = fake.call(1);
    let schema = &args[args
        .iter()
        .position(|arg| arg == "--json-schema")
        .expect("schema")
        + 1];
    assert!(schema.contains(r#""minItems":1"#) && schema.contains(r#""maxLength":40"#));
    assert!(stdin.starts_with("List the orchestrators the work in the brief below needs."));
    assert!(stdin.ends_with("<brief>\nA brief of two features.\n</brief>"));
}

#[test]
fn orchestrators_refuses_an_empty_list_a_long_label_or_extra_fields() {
    for answer in [
        json!({"orchestrators": []}),
        json!({"orchestrators": [{"label": "x".repeat(41)}]}),
        json!({"orchestrators": [{"label": "Search", "reason": "big"}]}),
        json!({"orchestrators": [{"label": "two\nlines"}]}),
    ] {
        let fake = orchestrating();
        let output = orchestrators(&fake, &answer);
        assert!(!output.status.success(), "{answer}");
        assert!(output.stdout.is_empty());
        assert_eq!(fake.calls(), 3, "asked again twice: {answer}");
    }
}

#[test]
fn init_writes_what_is_missing_and_the_command_then_checks_and_is_safe_to_run_again() {
    let fake = Fake::without_vendor();
    fake.install_super_skills();
    // The person's own config and table are there; the prompt notes are not.
    fake.write_config(
        "default",
        "code-writing: { vendor: claude, model: opus, effort: high, skills: [code-tdd] }\n",
    );
    fake.write_config(
        "orchestration",
        "questions: { hard: Is it hard? }\n\
         step_up: { when_any: [hard] }\n\
         roles: { freehand: { worker: { purpose: code-writing } } }\n\
         loop: { step_up_after: 2, block_after: 4, max_rounds: 8, on_block: request }\n\
         clean: { small_below: 50, small: code-writing, lenses: [], lens_timeout_s: 60 }\n",
    );
    fs::remove_file(fake.config_path("prompt")).expect("remove the prompt notes");

    let first = fake.stdout_of(&["init"]);

    let lines: Vec<&str> = first.lines().collect();
    assert!(lines[0].starts_with("unchanged ") && lines[0].ends_with("config-default.yaml"));
    assert!(lines[1].starts_with("wrote ") && lines[1].ends_with("config-prompt.yaml"));
    assert!(lines[2].starts_with("unchanged ") && lines[2].ends_with("config-orchestration.yaml"));
    assert!(lines[3].starts_with("wrote ") && lines[3].ends_with("policy.md"));
    assert_eq!(
        lines[4],
        format!("wrote path={CLAUDE_ENTRY} vendors=claude")
    );
    assert_eq!(
        lines[5],
        format!("wrote path={AGENTS_ENTRY} vendors=codex,agy")
    );
    assert!(lines[6].starts_with("wrote ") && lines[6].ends_with("AGENTS.md"));
    assert!(lines[7].starts_with("wrote ") && lines[7].ends_with("CLAUDE.md"));
    assert_eq!(
        lines[8..11],
        [
            "ok config-orchestration.yaml",
            "ok policy.md",
            "ok config-default.yaml purposes=1"
        ]
    );
    // After a blank line, the statement for the person; the lines above stay as they were.
    let config = fake.config_path("default").display().to_string();
    assert_eq!(lines[11], "");
    assert_eq!(real(lines[12]), format!("Config file: {}", real(&config)));
    assert_eq!(
        lines[13],
        "It was there already, and differs from super-code's defaults."
    );
    assert!(lines[14].starts_with("It gives each kind of work a vendor, a model and an effort. Check that you are happy with them before your first job"));
    assert!(fake.config_path("prompt").is_file());

    let second = fake.stdout_of(&["init"]);

    assert!(!second.contains("wrote "));
    assert!(second.contains(&format!("unchanged path={CLAUDE_ENTRY} vendors=claude")));

    // An edited policy stays, unless --force replaces it.
    let policy = fake.work().join(".super-code/policy.md");
    fs::write(&policy, "My own policy.\n").expect("edit the policy");
    fake.super_code(&["init"]).assert().success();
    assert_eq!(
        fs::read_to_string(&policy).expect("policy"),
        "My own policy.\n"
    );
    let forced = fake.stdout_of(&["init", "--force"]);
    assert!(
        forced.contains("replaced ") && forced.contains("policy.md"),
        "{forced}"
    );
    assert_ne!(
        fs::read_to_string(&policy).expect("policy"),
        "My own policy.\n"
    );
}

/// `text` with macOS's `/private` prefix of temporary folders taken out, as
/// the tests name a folder by the path they made and super-code by its real one.
fn real(text: &str) -> String {
    text.replace("/private/var/", "/var/")
}

#[test]
fn init_says_where_the_config_it_created_is_and_to_check_its_models() {
    let fake = Fake::without_vendor();
    fs::remove_file(fake.config_path("default")).ok();

    // The default config names skills and the fake has no `super-skills`, so
    // the check fails; the statement is printed all the same.
    let init = || {
        let output = fake.super_code(&["init"]).output().expect("run init");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let first = real(&init());
    let second = init();

    let config = real(&fake.config_path("default").display().to_string());
    assert!(first.contains(&format!("\nConfig file: {config}\nsuper-code init created it just now, with super-code's default models.\n")), "{first}");
    assert!(
        second.contains("It was there already, and still holds super-code's default models.\n"),
        "{second}"
    );
}

#[test]
fn start_notes_in_the_job_folder_that_it_created_the_default_config() {
    let fake = orchestrating();
    answers(&fake, &[], false, "");
    let default = fake.config_path("default");
    fs::remove_file(&default).expect("remove the config");

    fake.super_code(&["start", "--vendor", "claude", "first"])
        .assert()
        .success();
    fake.super_code(&["start", "--vendor", "claude", "second"])
        .assert()
        .success();

    assert!(default.is_file());
    let created =
        |job: &str| fake.project_file(&format!(".super-code/jobs/{job}/config-created.txt"));
    assert!(created("1").is_file());
    assert!(
        !created("2").exists(),
        "the second job found the file there"
    );
}

#[test]
fn init_reports_a_config_that_names_a_missing_skill_after_writing_the_files() {
    let fake = orchestrating();
    fake.write_config(
        "default",
        "code-lead: { vendor: claude, model: opus, effort: high, skills: [no-such-skill] }\n",
    );

    let output = fake.super_code(&["init"]).output().expect("run init");

    assert_eq!(output.status.code(), Some(1));
    assert!(stderr_of(&output).contains("invalid config-default.yaml"));
    assert!(fake.project_file(CLAUDE_ENTRY).is_file());
}

#[test]
fn a_repository_named_by_the_environment_does_not_replace_the_folder_given() {
    // Git sets GIT_DIR for a hook. super-code must still look at its own folder.
    let fake = Fake::without_vendor();
    fake.install_super_skills();
    let elsewhere = fake.path("elsewhere.git");
    let made = crate::support::test_git()
        .args(["init", "-q", "--bare"])
        .arg(&elsewhere)
        .status()
        .expect("git");
    assert!(made.success());

    let output = fake
        .super_code(&["init"])
        .env("GIT_DIR", &elsewhere)
        .output()
        .expect("run init");

    assert!(stderr_of(&output).contains("not in a git repository"));
}

/// The stdout of `init` with `args`, whether or not its config check passes.
fn init(fake: &Fake, args: &[&str]) -> String {
    let output = fake
        .super_code(&[&["init"], args].concat())
        .output()
        .expect("run super-code");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn init_keeps_the_codebase_map_on_top_of_agents_md_and_claude_md_imports_it() {
    let fake = Fake::without_vendor();
    fs::write(fake.project_file("AGENTS.md"), "# Our rules\n\nBe kind.\n").expect("agents");
    fs::write(fake.project_file("CLAUDE.md"), "Use tabs.").expect("claude");

    let first = init(&fake, &[]);
    let agents = fs::read_to_string(fake.project_file("AGENTS.md")).expect("agents");
    let stale = agents.replace("Start here.", "Old words.");
    fs::write(fake.project_file("AGENTS.md"), &stale).expect("stale");
    let second = init(&fake, &[]);
    let third = init(&fake, &[]);

    assert!(
        first.contains("wrote ") && first.contains("AGENTS.md\n"),
        "{first}"
    );
    assert!(agents.starts_with("<!-- super-code:codebase -->\n## Codebase map\n"));
    assert!(agents.ends_with("<!-- /super-code:codebase -->\n\n# Our rules\n\nBe kind.\n"));
    for line in [
        "- `super-code codebase --only code --with-context`: the source files and what each is \
         for. Start here.",
        "- `super-code codebase --with-context`: add the first sentence of each source file's \
         opening comment to its line.",
        "`--for-human`: write the tree to CODEBASE.md instead of printing it",
        "- `super-code smells`: list every flag comment",
        "zig, perl).",
    ] {
        assert!(agents.contains(line), "no `{line}` in:\n{agents}");
    }
    assert_eq!(
        fs::read_to_string(fake.project_file("CLAUDE.md")).expect("claude"),
        "Use tabs.\n\n@AGENTS.md\n"
    );
    assert!(
        second.contains("replaced ") && second.contains("unchanged "),
        "{second}"
    );
    assert_eq!(
        fs::read_to_string(fake.project_file("AGENTS.md")).expect("agents"),
        agents
    );
    assert!(
        third
            .lines()
            .filter(|line| line.ends_with("AGENTS.md") || line.ends_with("CLAUDE.md"))
            .all(|line| line.starts_with("unchanged ")),
        "{third}"
    );
}
