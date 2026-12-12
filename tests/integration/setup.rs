//! Provides the tests of setting a project up — `install` writes the entry points
//! of each vendor and `init` writes what is missing and checks it — to support a
//! first command a person runs once so that it never overwrites a person's file and
//! says what it found.

use std::fs;

use crate::support::{Fake, stderr_of, test_git};

const CLAUDE_ENTRY: &str = ".claude/commands/super-code.md";
const AGENTS_ENTRY: &str = ".agents/skills/super-code/SKILL.md";

/// `text` with macOS's `/private` prefix of temporary folders taken out, as
/// the tests name a folder by the path they made and super-code by its real one.
fn real(text: &str) -> String {
    text.replace("/private/var/", "/var/")
}

#[test]
fn init_sets_a_project_up_once_and_never_overwrites_a_persons_file() {
    // `init` writes one file for Claude and one that Codex and Antigravity share.
    let fake = Fake::without_vendor();
    let first = init_stdout(&fake, &[]);
    assert!(
        first.contains(
            "wrote path=.claude/commands/super-code.md vendors=claude\n\
             wrote path=.agents/skills/super-code/SKILL.md vendors=codex,agy\n"
        ),
        "init writes both entry points:\n{first}"
    );
    let claude = fs::read_to_string(fake.project_file(CLAUDE_ENTRY)).expect("claude file");
    let agents = fs::read_to_string(fake.project_file(AGENTS_ENTRY)).expect("skill file");
    assert!(
        claude.contains("```!\nsuper-code start --vendor claude <<'SUPER_CODE_REQUEST'\n$ARGUMENTS\nSUPER_CODE_REQUEST\n```")
            && claude.contains("SUPER_CODE_REQUEST\n```\n\nYou are the lead"),
        "claude's command starts super-code with the request:\n{claude}"
    );
    assert!(
        agents.starts_with("---\nname: super-code\n")
            && agents.contains("outside the sandbox.\n\nYou are the lead"),
        "the shared skill:\n{agents}"
    );
    for (name, text) in [("claude", &claude), ("agents", &agents)] {
        for said in [
            "super-code orchestrators --brief-file <job folder>/brief.md",
            "give them a choice they answer with one keystroke",
            "Claude Code: AskUserQuestion; Codex: request_user_input",
            "Resolve routine questions from the project",
            "When the screen ends with \"To start:\", run `super-code packets start <N>`",
            "super-code sessions <N>",
            "super-code message <RUN> <TEXT>",
            "super-code packets finish <N> <choice>",
            "Never infer permission to publish from approval to build",
        ] {
            assert!(text.contains(said), "the {name} entry lacks `{said}`");
        }
        for unsaid in ["has confirmed it", "whether to apply"] {
            assert!(!text.contains(unsaid), "the {name} entry says `{unsaid}`");
        }
    }
    assert!(
        init_stdout(&fake, &["--vendor", "agy"])
            .contains("unchanged path=.agents/skills/super-code/SKILL.md vendors=agy\n"),
        "a second init changes nothing"
    );

    // A changed file is left unless forced; a vendor with no entry point is refused.
    let path = fake.project_file(CLAUDE_ENTRY);
    fs::write(&path, "my own command\n").expect("edit");
    fs::remove_file(fake.project_file(AGENTS_ENTRY)).expect("remove");
    let output = fake.super_code(&["init"]).output().expect("init");
    assert!(
        !output.status.success()
            && String::from_utf8_lossy(&output.stdout)
                .contains("wrote path=.agents/skills/super-code/SKILL.md vendors=codex,agy\n")
            && stderr_of(&output)
                .contains("may hold your changes: .claude/commands/super-code.md; pass --force"),
        "init leaves a changed file: {}",
        stderr_of(&output)
    );
    assert_eq!(
        fs::read_to_string(&path).expect("kept"),
        "my own command\n",
        "the person's file is kept"
    );
    assert!(
        init_stdout(&fake, &["--vendor", "claude", "--force"])
            .contains("replaced path=.claude/commands/super-code.md vendors=claude\n"),
        "init --force replaces it"
    );
    assert!(
        fs::read_to_string(&path)
            .expect("replaced")
            .contains("super-code start"),
        "the replaced file"
    );
    let cursor = fake.refused(&["init", "--vendor", "cursor"], 1);
    assert!(
        cursor.contains("no /super-code entry point for cursor"),
        "init for cursor: {cursor}"
    );

    // `init` writes what is missing, then checks, and is safe to run again.
    let fake = Fake::without_vendor();
    fake.install_super_skills();
    fake.write_config(
        "default",
        "code-lens: { vendor: claude, model: opus, effort: high, skills: [test-tdd] }\n",
    );
    fake.write_config(
        "orchestration",
        "questions: { hard: Is it hard? }\n\
         step_up: { when_any: [hard] }\n\
         roles: { freehand: { worker: { purpose: code-lens } } }\n\
         loop: { step_up_after: 2, block_after: 4, max_rounds: 8, on_block: request }\n\
         clean: { small_below: 50, small: code-lens, lenses: [], lens_timeout_s: 60 }\n",
    );
    fs::remove_file(fake.config_path("prompt")).expect("remove the prompt notes");
    let first = fake.stdout_of(&["init"]);
    let lines: Vec<&str> = first.lines().collect();
    assert!(
        lines[0].starts_with("unchanged ")
            && lines[0].ends_with("config-default.yaml")
            && lines[1].starts_with("wrote ")
            && lines[1].ends_with("config-prompt.yaml")
            && lines[2].starts_with("unchanged ")
            && lines[2].ends_with("config-orchestration.yaml"),
        "init writes only the missing notes:\n{first}"
    );
    assert!(
        lines[3].starts_with("wrote ") && lines[3].ends_with(".super-code/policy.md"),
        "init writes the policy:\n{first}"
    );
    assert_eq!(
        lines[4..6],
        [
            format!("wrote path={CLAUDE_ENTRY} vendors=claude").as_str(),
            &format!("wrote path={AGENTS_ENTRY} vendors=codex,agy"),
        ],
        "init installs the entry points"
    );
    assert!(
        lines[6].starts_with("wrote ")
            && lines[6].ends_with("AGENTS.md")
            && lines[7].starts_with("wrote ")
            && lines[7].ends_with("CLAUDE.md"),
        "init writes the codebase map and has CLAUDE.md import it:\n{first}"
    );
    assert_eq!(
        lines[8..11],
        [
            "ok config-orchestration.yaml",
            "ok policy.md",
            "ok config-default.yaml purposes=1"
        ],
        "init checks the configs"
    );
    let config = fake.config_path("default").display().to_string();
    assert_eq!(lines[11], "", "a blank line before the statement");
    assert_eq!(
        real(lines[12]),
        format!("Config file: {}", real(&config)),
        "the statement names the config"
    );
    assert_eq!(
        lines[13], "It was there already, and differs from super-code's defaults.",
        "the statement says the config is the person's"
    );
    assert!(
        lines[14].starts_with("It gives each kind of work a vendor, a model and an effort. Check that you are happy with them before your first job"),
        "the statement says to check the models: {}",
        lines[14]
    );
    let second = fake.stdout_of(&["init"]);
    assert!(
        !second.contains("wrote ")
            && second.contains(&format!("unchanged path={CLAUDE_ENTRY} vendors=claude")),
        "a second init writes nothing:\n{second}"
    );
    // An edited policy stays, unless --force replaces it.
    let policy = fake.work().join(".super-code/policy.md");
    fs::write(&policy, "My own policy.\n").expect("edit the policy");
    fake.super_code(&["init"]).assert().success();
    assert_eq!(
        fs::read_to_string(&policy).expect("policy"),
        "My own policy.\n",
        "init leaves an edited policy"
    );
    let forced = fake.stdout_of(&["init", "--force"]);
    assert!(
        forced.contains("replaced ") && forced.contains("policy.md"),
        "--force replaces the policy:\n{forced}"
    );

    // `init` of a project with no config says it made the example; a config
    // that names a missing skill is reported after the files are written.
    let fake = Fake::without_vendor();
    fs::remove_file(fake.config_path("default")).expect("remove");
    let init = || {
        let output = fake.super_code(&["init"]).output().expect("run init");
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr_of(&output),
        )
    };
    let (code, first, errors) = init();
    let config = real(&fake.config_path("default").display().to_string());
    assert!(
        real(&first).contains(&format!(
            "\nConfig file: {config}\nsuper-code init created it just now, with super-code's default models.\n"
        )),
        "init says it created the config:\n{first}"
    );
    assert!(
        code == Some(1) && errors.contains("invalid config-default.yaml"),
        "the example names skills and there is no super-skills: {errors}"
    );
    assert!(
        fake.project_file(CLAUDE_ENTRY).is_file(),
        "the files are written all the same"
    );
    let (_, second, _) = init();
    assert!(
        second.contains("It was there already, and still holds super-code's default models.\n"),
        "init says the config still holds the defaults:\n{second}"
    );

    // A codebase map that cannot be written fails init, after the configs are checked.
    let fake = Fake::without_vendor();
    fs::create_dir(fake.project_file("AGENTS.md")).expect("a folder where the map goes");
    let output = fake.super_code(&["init"]).output().expect("run init");
    assert!(
        output.status.code() == Some(1)
            && String::from_utf8_lossy(&output.stdout).contains("ok config-default.yaml")
            && stderr_of(&output).contains("AGENTS.md"),
        "init checks the configs and then names the map: {output:?}"
    );

    // The codebase map stays on top of AGENTS.md, CLAUDE.md imports it, and a
    // stale map is replaced while the person's own text is kept.
    let fake = Fake::without_vendor();
    fs::write(fake.project_file("AGENTS.md"), "# Our rules\n\nBe kind.\n").expect("agents");
    fs::write(fake.project_file("CLAUDE.md"), "Use tabs.").expect("claude");
    let first = init_stdout(&fake, &[]);
    let agents = fs::read_to_string(fake.project_file("AGENTS.md")).expect("agents");
    fs::write(
        fake.project_file("AGENTS.md"),
        agents.replace("Start here.", "Old words."),
    )
    .expect("stale");
    let second = init_stdout(&fake, &[]);
    let third = init_stdout(&fake, &[]);
    assert!(
        first.contains("wrote ") && first.contains("AGENTS.md\n"),
        "the map is written:\n{first}"
    );
    assert!(
        agents.starts_with(
            "<!-- super-code:codebase -->\nWhere this file or a skill disagrees with the code, the code is right",
        ) && agents.contains("\n## Codebase map\n")
            && agents.ends_with("<!-- /super-code:codebase -->\n\n# Our rules\n\nBe kind.\n"),
        "the map is on top of the person's text:\n{agents}"
    );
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
        "Use tabs.\n\n@AGENTS.md\n",
        "CLAUDE.md imports AGENTS.md"
    );
    assert!(
        second.contains("replaced ") && second.contains("unchanged "),
        "a stale map is replaced:\n{second}"
    );
    assert_eq!(
        fs::read_to_string(fake.project_file("AGENTS.md")).expect("agents"),
        agents,
        "the replaced map is the current one"
    );
    assert!(
        third
            .lines()
            .filter(|line| line.ends_with("AGENTS.md") || line.ends_with("CLAUDE.md"))
            .all(|line| line.starts_with("unchanged ")),
        "a third init changes neither:\n{third}"
    );

    // A repository named by the environment does not replace the folder given.
    let fake = Fake::without_vendor();
    fake.install_super_skills();
    let elsewhere = fake.path("elsewhere.git");
    let made = test_git()
        .args(["init", "-q", "--bare"])
        .arg(&elsewhere)
        .status()
        .expect("git");
    assert!(made.success(), "a bare repository elsewhere");
    let output = fake
        .super_code(&["init"])
        .env("GIT_DIR", &elsewhere)
        .output()
        .expect("run init");
    assert!(
        stderr_of(&output).contains("not in a git repository"),
        "init under a hook looks at its own folder: {}",
        stderr_of(&output)
    );
}

#[test]
fn every_command_finds_the_project_from_a_subfolder_and_a_nested_project_keeps_its_own() {
    let fake = Fake::without_vendor();
    let made = test_git()
        .args(["init", "-q"])
        .current_dir(fake.work())
        .status()
        .expect("git");
    assert!(made.success(), "a repository");
    let deep = fake.work().join("src/deep");
    fs::create_dir_all(&deep).expect("a subfolder");
    let in_folder = |folder: &std::path::Path, args: &[&str]| {
        let output = fake
            .super_code(args)
            .current_dir(folder)
            .env_remove("SUPER_CODE_STORE")
            .output()
            .expect("super-code");
        assert!(
            output.status.success(),
            "{args:?} in {}: {}",
            folder.display(),
            stderr_of(&output)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    };

    // A halt raised at the top is seen from a subfolder, which gains no folder of its own.
    fake.super_code(&["halt", "raise", "test-halt", "raised at the top"])
        .env_remove("SUPER_CODE_STORE")
        .assert()
        .code(3);
    let seen = in_folder(&deep, &["halt", "show"]);
    assert!(seen.contains("test-halt"), "the store of the top: {seen}");
    let listed = in_folder(&deep, &["config", "list"]);
    assert!(
        listed.contains("purpose="),
        "the configs of the top: {listed}"
    );
    assert!(
        !deep.join(".super-code").exists() && !fake.work().join("src/.super-code").exists(),
        "nothing new in the subfolder"
    );

    // A nested project's own folder wins over the outer repository's top.
    let inner = fake.work().join("inner");
    fs::create_dir_all(inner.join(".super-code")).expect("a nested project");
    fs::create_dir_all(inner.join("x")).expect("its subfolder");
    in_folder(&inner.join("x"), &["config", "list"]);
    assert!(
        inner.join(".super-code/config-default.yaml").is_file(),
        "the nested project's own folder wins over the outer repository's top"
    );
}

/// The stdout of `init` with `args`, whether or not its config check passes.
fn init_stdout(fake: &Fake, args: &[&str]) -> String {
    let output = fake
        .super_code(&[&["init"], args].concat())
        .output()
        .expect("run super-code");
    String::from_utf8_lossy(&output.stdout).into_owned()
}
