//! Provides project setup and discovery tests, to support repeatable initialization
//! so that local edits survive and nested commands use their own project.

use crate::support::{Fake, assert_has, stderr_of, stdout};
use std::fs;

const CLAUDE: &str = ".claude/commands/super-code.md";
const AGENTS: &str = ".agents/skills/super-code/SKILL.md";
const POLICY: &str = ".super-code/policy.md";

#[test]
fn init_reports_what_it_wrote_and_replaces_custom_files_only_with_force() {
    let fake = Fake::without_vendor();
    fake.install_super_skills();
    let lens = "code-lens: { vendor: claude, model: opus, effort: high, skills: [test-tdd] }";
    fake.write_config("default", lens);
    let table = include_str!("../../src/config/orchestration.yaml");
    fake.write_config("orchestration", table);
    fs::remove_file(fake.config_path("prompt")).unwrap();
    let init = || fake.stdout_of(&["init"]);
    let config = fake.work().join(".super-code/config-default.yaml");
    let expected = format!("unchanged ./.super-code/config-default.yaml
wrote ./.super-code/config-prompt.yaml
unchanged ./.super-code/config-orchestration.yaml
wrote ./.super-code/policy.md
wrote path={CLAUDE} vendors=claude
wrote path={AGENTS} vendors=codex,agy
wrote ./AGENTS.md
wrote ./CLAUDE.md
ok config-orchestration.yaml
ok policy.md
ok config-default.yaml purposes=1

Config file: {}
It was there already, and differs from super-code's defaults.
It gives each kind of work a vendor, a model and an effort. Check that you are happy with them before your first job", config.display());
    let first = init();
    assert!(first.starts_with(&expected), "{first}");
    let claude = fake.read(CLAUDE);
    let agents = fake.read(AGENTS);
    let entry = "```!\nsuper-code start --vendor claude <<'SUPER_CODE_REQUEST'\n$ARGUMENTS\nSUPER_CODE_REQUEST\n```\n\nYou are the lead";
    assert!(claude.contains(entry));
    assert!(agents.starts_with("---\nname: super-code\n"));
    assert!(agents.contains("outside the sandbox.\n\nYou are the lead"));
    let steps = [
        "super-code orchestrators --brief-file <job folder>/brief.md",
        "give them a choice they answer with one keystroke",
        "Claude Code: AskUserQuestion; Codex: request_user_input",
        "Resolve routine questions from the project",
        "When the screen ends with \"To start:\", run `super-code packets start <N>`",
        "super-code sessions <N>",
        "super-code message <RUN> <TEXT>",
        "super-code packets finish <N> <choice>",
        "Never infer permission to publish from approval to build",
    ];
    for text in [&claude, &agents] {
        assert_has(text, &steps);
        assert!(!text.contains("has confirmed it") && !text.contains("whether to apply"));
    }
    let second = init();
    assert!(!second.contains("wrote "));
    assert!(second.contains(&format!("unchanged path={CLAUDE} vendors=claude")));
    let agy = fake.stdout_of(&["init", "--vendor", "agy", "--vendor", "agy"]);
    let line = format!("unchanged path={AGENTS} vendors=agy\n");
    assert_eq!(agy.matches(&line).count(), 1);
    let policy = fake.read(POLICY);
    fake.write(POLICY, "My own policy.");
    fake.write(CLAUDE, "My own command");
    fs::remove_file(fake.project_file(AGENTS)).unwrap();
    let error = format!("may hold your changes: {CLAUDE}; pass --force");
    let wrote = format!("wrote path={AGENTS} vendors=codex,agy\n");
    assert!(failed_init(&fake, &error).contains(&wrote));
    assert_eq!(fake.read(POLICY), "My own policy.");
    assert_eq!(fake.read(CLAUDE), "My own command");
    assert_eq!(fake.read(AGENTS), agents);
    let replaced = fake.stdout_of(&["init", "--vendor", "claude", "--force"]);
    assert!(replaced.contains(&format!("replaced path={CLAUDE} vendors=claude\n")));
    assert!(replaced.contains("replaced ./.super-code/policy.md"));
    assert_eq!(fake.read(POLICY), policy);
    assert_eq!(fake.read(CLAUDE), claude);
    let cursor = ["init", "--vendor", "cursor"];
    fake.rejects(&cursor, "no /super-code entry point for cursor");
}

fn failed_init(fake: &Fake, reason: &str) -> String {
    let result = fake.super_code(&["init"]).assert().code(1);
    let out = result.get_output();
    assert_has(&stderr_of(out), &[reason]);
    String::from_utf8(out.stdout.clone()).unwrap()
}

#[test]
fn init_reports_config_and_map_failures_after_trying_every_step() {
    let fake = Fake::without_vendor();
    fs::remove_file(fake.config_path("default")).unwrap();
    let init = || failed_init(&fake, "invalid config-default.yaml");
    let config = fake.work().join(".super-code/config-default.yaml");
    let created = "super-code init created it just now, with super-code's default models.";
    assert!(init().contains(&format!("\nConfig file: {}\n{created}\n", config.display())));
    assert!(fake.project_file(CLAUDE).is_file());
    let same = "It was there already, and still holds super-code's default models.\n";
    assert!(init().contains(same));

    let fake = Fake::without_vendor();
    fs::create_dir(fake.project_file("AGENTS.md")).unwrap();
    assert!(failed_init(&fake, "AGENTS.md").contains("ok config-default.yaml"));
}

#[test]
fn refreshing_a_profile_preserves_project_rules_and_existing_defaults() {
    let fake = Fake::without_vendor();
    fake.install_super_skills();
    fake.write("AGENTS.md", "# Our rules\n\nBe kind.\n");
    fake.write("CLAUDE.md", "Use tabs.");
    let init = || fake.stdout_of(&["init", "--profile", "codex-agy"]);
    let default = || fake.read(".super-code/config-default.yaml");
    let original = default();
    assert!(init().contains("wrote ./AGENTS.md\n"));
    assert_eq!(default(), original);
    let profile = fake.read(".super-code/config-codex-agy.yaml");
    assert!(!profile.contains("vendor: claude"));
    let agents = fake.read("AGENTS.md");
    let end = "<!-- /super-code:codebase -->";
    let (block, _) = include_str!("../../AGENTS.md").split_once(end).unwrap();
    assert_eq!(agents, format!("{block}{end}\n\n# Our rules\n\nBe kind.\n"));
    fake.write("AGENTS.md", agents.replace("Start here.", "Old words."));
    fs::remove_file(fake.config_path("default")).unwrap();
    assert!(init().contains("replaced ./AGENTS.md"));
    assert_eq!(default(), profile);
    assert_has(&init(), &["unchanged ./AGENTS.md", "unchanged ./CLAUDE.md"]);
    assert_eq!(fake.read("AGENTS.md"), agents);
    assert_eq!(fake.read("CLAUDE.md"), "Use tabs.\n\n@AGENTS.md\n");

    fake.git("init -q --bare ../elsewhere.git");
    let mut hook = fake.super_code(&["init"]);
    hook.env("GIT_DIR", fake.path("elsewhere.git"));
    assert!(stderr_of(&hook.output().unwrap()).contains("not in a git repository"));
}

#[test]
fn the_nearest_project_wins_even_inside_an_outer_git_repository() {
    let fake = Fake::without_vendor();
    fake.git("init -q");
    let cmd = |dir, args: &[&str]| {
        let mut command = fake.super_code(args);
        let cwd = fake.project_file(dir);
        command.current_dir(cwd).env_remove("SUPER_CODE_STORE");
        command
    };
    for dir in ["src/deep", "inner/.super-code", "inner/x"] {
        fs::create_dir_all(fake.project_file(dir)).unwrap();
    }
    let raise = ["halt", "raise", "test-halt", "root"];
    cmd(".", &raise).assert().code(3);
    assert!(stdout(cmd("src/deep", &["halt", "show"])).contains("test-halt"));
    let list = ["config", "list"];
    assert!(stdout(cmd("src/deep", &list)).contains("purpose="));
    assert!(!fake.project_file("src/deep/.super-code").exists());
    assert!(!fake.project_file("src/.super-code").exists());
    stdout(cmd("inner/x", &list));
    let inner = fake.project_file("inner/.super-code/config-default.yaml");
    assert!(inner.is_file());
    assert!(stdout(cmd("inner/x", &["halt", "show"])).is_empty());
}
