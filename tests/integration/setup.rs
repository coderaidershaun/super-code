//! Provides project setup and discovery tests, to support repeatable initialization
//! so that local edits survive and nested commands use their own project.

use crate::support::{Fake, assert_has, stderr_of, stdout};
use std::fs;

const CLAUDE: &str = ".claude/commands/super-code.md";
const AGENTS: &str = ".agents/skills/super-code/SKILL.md";
const MASTER_CLAUDE: &str = ".claude/commands/super-master.md";
const MASTER_AGENTS: &str = ".agents/skills/super-master/SKILL.md";
const POLICY: &str = ".super-code/policy.md";

#[test]
fn init_selects_every_route_and_installs_the_matching_entry() {
    use std::collections::BTreeSet;
    use super_code::config::{CHALLENGER, Configs, TIERS, built_in_purposes};

    for vendor in [None, Some("codex"), Some("claude"), Some("agy")] {
        let fake = Fake::without_vendor();
        fake.install_super_skills();
        fs::remove_file(fake.config_path("default")).unwrap();
        let flag = vendor.map(|name| format!("--{name}"));
        let mut args = vec!["init"];
        args.extend(flag.as_deref());
        fake.stdout_of(&args);
        let configs = Configs::of(&fake.work());
        let routes = configs.load("default").unwrap();
        for (purpose, default) in built_in_purposes() {
            assert_eq!(routes[&purpose].skills, default.skills, "{purpose}");
        }
        for tier in TIERS.into_iter().chain([CHALLENGER]) {
            let resolved = configs.resolve_tier("default", tier).unwrap();
            assert_eq!(resolved.file, "config-default.yaml");
            assert_eq!(resolved.purpose, format!("tier-{tier}"));
        }
        let expected = match vendor {
            None => BTreeSet::from(["agy", "claude", "codex"]),
            Some(name) => BTreeSet::from([name]),
        };
        let actual: BTreeSet<_> = routes.values().map(|agent| agent.vendor.as_str()).collect();
        assert_eq!(actual, expected);
        let claude = expected.contains("claude");
        assert_eq!(fake.project_file(CLAUDE).exists(), claude);
        assert_eq!(fake.project_file("CLAUDE.md").exists(), claude);
        assert_eq!(fake.project_file(AGENTS).exists(), vendor != Some("claude"));
        assert_eq!(fake.project_file(MASTER_CLAUDE).exists(), claude);
        assert_eq!(
            fake.project_file(MASTER_AGENTS).exists(),
            vendor != Some("claude")
        );
        assert!(fake.project_file("AGENTS.md").exists());
        assert!(!fake.stdout_of(&args).contains("wrote "));
    }
}

#[test]
fn init_refuses_ambiguous_routing_before_writing_and_keeps_custom_profiles() {
    let fake = Fake::without_vendor();
    fake.install_super_skills();
    let default = fake.read(".super-code/config-default.yaml");
    for flags in [
        &["--codex", "--claude"][..],
        &["--agy", "--codex"],
        &["--claude", "--agy"],
        &["--profile", "codex-agy", "--codex"],
    ] {
        fake.super_code(&["init"]).args(flags).assert().code(2);
        assert!(!fake.project_file(POLICY).exists());
    }
    let installed = fake.stdout_of(&["init", "--codex"]);
    assert!(installed.contains("super-code start --config codex"));
    assert_eq!(fake.read(".super-code/config-default.yaml"), default);
    let configs = super_code::config::Configs::of(&fake.work());
    let profile = configs.load("codex").unwrap();
    assert!(
        profile
            .values()
            .all(|route| route.vendor.as_str() == "codex")
    );
    fake.write_config("codex", &default);
    fake.rejects(&["init", "--codex", "--force"], "config-codex.yaml");
    assert_eq!(fake.read(".super-code/config-codex.yaml"), default);
}

#[test]
fn an_explicit_provider_is_active_for_new_commands_even_in_an_existing_project() {
    let fake = Fake::without_vendor();
    fake.install_super_skills();
    let default = fake.read(".super-code/config-default.yaml");
    for (i, vendor) in ["codex", "claude", "agy"].iter().enumerate() {
        fake.install(vendor);
        fake.stdout_of(&["init", &format!("--{vendor}")]);
        let stream = match *vendor {
            "codex" => crate::support::streams::codex_stream("done"),
            "claude" => crate::support::streams::claude_stream("done"),
            _ => crate::support::streams::agy_stream("done"),
        };
        fake.set("stdout", &stream);
        fake.stdout_of(&["run", "--tier", "frontier", "review"]);
        let run = fake.record(&(i + 1).to_string());
        assert_eq!(run["vendor"], *vendor);
        assert_eq!(run["config"], *vendor);
        assert_eq!(fake.read(".super-code/config-default.yaml"), default);
    }
    fake.stdout_of(&["init"]);
    fake.stdout_of(&["run", "--purpose", "ask-claude", "review"]);
    assert_eq!(fake.record("4")["config"], "default");
}

#[test]
fn a_fresh_provider_install_can_switch_back_to_mixed_without_rewriting_saved_jobs() {
    let fake = Fake::without_vendor();
    fake.install_super_skills();
    fake.install("codex");
    fake.install("claude");
    fs::remove_file(fake.config_path("default")).unwrap();
    fake.stdout_of(&["init", "--codex"]);
    fake.set("stdout", &crate::support::streams::codex_stream("done"));
    fake.stdout_of(&["run", "--tier", "frontier", "review"]);
    assert_eq!(fake.record("1")["vendor"], "codex");
    fake.stdout_of(&["init"]);
    fake.set("stdout", &crate::support::streams::claude_stream("done"));
    fake.stdout_of(&["run", "--tier", "frontier", "review"]);
    assert_eq!(fake.record("2")["vendor"], "claude");
    fake.set("stdout", &crate::support::streams::codex_stream("done"));
    fake.stdout_of(&["run", "--resume", "1", "review"]);
    assert_eq!(fake.record("3")["vendor"], "codex");
}

#[test]
fn bare_init_recognizes_all_unchanged_older_defaults_and_respects_edits() {
    for original in [
        include_str!("../fixtures/default-claude.yaml"),
        include_str!("../../src/config/codex-agy.yaml"),
    ] {
        let fake = Fake::without_vendor();
        fake.install_super_skills();
        fake.write_config("default", original);
        fake.stdout_of(&["init"]);
        assert_eq!(fake.read(".super-code/config-name.txt"), "mixed\n");
        assert_eq!(
            fake.read(".super-code/config-mixed.yaml"),
            include_str!("../../src/config/default.yaml")
        );
        assert_eq!(fake.read(".super-code/config-default.yaml"), original);
        fake.write_config("default", &format!("{original}\n# Keep our routes\n"));
        fake.stdout_of(&["init"]);
        assert_eq!(fake.read(".super-code/config-name.txt"), "default\n");
    }
}

#[test]
fn an_unmodified_previous_entry_upgrades_but_a_customized_one_stays() {
    let old = include_str!("../fixtures/entry-0.2.0/steps.md");
    let shared = include_str!("../fixtures/entry-0.2.0/agents-skill.md");
    let claude = include_str!("../fixtures/entry-0.2.0/claude.md");
    for (file, header, flag) in [(AGENTS, shared, "--codex"), (CLAUDE, claude, "--claude")] {
        let fake = Fake::without_vendor();
        fake.install_super_skills();
        fake.write_config("default", include_str!("../fixtures/default-claude.yaml"));
        let previous = format!("{header}\n{old}");
        fs::create_dir_all(fake.project_file(file).parent().unwrap()).unwrap();
        fake.write(file, &previous);
        fake.stdout_of(&["init", flag]);
        assert!(fake.read(file).contains("quota exhaustion"));
        let custom = format!("{previous}\nOur own instructions.\n");
        fake.write(file, &custom);
        fake.rejects(&["init", flag], "may hold your changes");
        assert_eq!(fake.read(file), custom);
    }
}

#[test]
fn forcing_setup_cannot_overwrite_files_through_symbolic_links() {
    use std::os::unix::fs::symlink;
    for target in [POLICY, AGENTS, MASTER_AGENTS, ".agents/skills", "AGENTS.md"] {
        let fake = Fake::without_vendor();
        fake.install_super_skills();
        let outside = fake.path("elsewhere");
        let dest = fake.project_file(target);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        if target.ends_with("skills") {
            fs::create_dir_all(&outside).unwrap();
        } else {
            fs::write(&outside, "mine").unwrap();
        }
        symlink(&outside, &dest).unwrap();
        fake.rejects(&["init", "--codex", "--force"], "symbolic link");
        if outside.is_dir() {
            assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        } else {
            assert_eq!(fs::read_to_string(&outside).unwrap(), "mine");
        }
    }
}

#[test]
fn a_failed_install_never_claims_to_select_a_profile_or_falls_back_silently() {
    let fake = Fake::without_vendor();
    fake.install_super_skills();
    fake.stdout_of(&["init"]);
    fake.stdout_of(&["init", "--codex"]);
    fake.write(CLAUDE, "customized");
    let failed = fake.super_code(&["init", "--claude"]).assert().code(1);
    assert!(!String::from_utf8_lossy(&failed.get_output().stdout).contains("New jobs use"));
    assert_eq!(fake.read(".super-code/config-name.txt"), "codex\n");
    fs::remove_file(fake.config_path("codex")).unwrap();
    fake.rejects(&["run", "--tier", "small", "check"], "config-codex.yaml");
    fake.rejects(&["config", "check"], "config-codex.yaml");
    fake.stdout_of(&["init", "--codex"]);
    fake.stdout_of(&["config", "check"]);
}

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
wrote path={MASTER_CLAUDE} vendors=claude
wrote path={AGENTS} vendors=codex,agy
wrote path={MASTER_AGENTS} vendors=codex,agy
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
    let master = fake.read(MASTER_AGENTS);
    assert!(master.starts_with("---\nname: super-master\n"));
    for skill in [&master, &fake.read(MASTER_CLAUDE)] {
        assert_has(
            skill,
            &[
                "super-code master resume",
                "super-code master launch",
                "super-code master wait",
                "three active jobs",
                "explicitly agrees",
                "super-code master limit M COUNT --user-approved",
                "super-code downtime JOB",
                "super-code sessions --peers",
                "--retry JOB --instruction -",
                "--release-stop",
                "super-code inbox --lead",
                "super-code reply",
                "super-code packets verify",
                "local_only",
            ],
        );
        assert!(
            !skill.contains("```!"),
            "a resume must never expand to a fresh job"
        );
    }
    let entry = "```!\nsuper-code start --from-skill --vendor claude <<'SUPER_CODE_REQUEST'\n$ARGUMENTS\nSUPER_CODE_REQUEST\n```\n\nYou are the lead";
    assert!(claude.contains(entry));
    assert!(agents.starts_with("---\nname: super-code\n"));
    assert!(agents.contains("outside the sandbox.\n\nYou are the lead"));
    let steps = [
        "super-code start --from-skill",
        "super-code resume <N>",
        "super-code orchestrators --brief-file <job folder>/brief.md",
        "give them a choice they answer with one keystroke",
        "Claude Code: AskUserQuestion; Codex: request_user_input",
        "Resolve routine questions from the project",
        "When the screen ends with \"To start:\", run `super-code packets start <N>`",
        "super-code sessions <N>",
        "super-code downtime <N>",
        "super-code run --resume <RUN> --summary",
        "super-code message <RUN> <TEXT>",
        "super-code clean <N>",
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
