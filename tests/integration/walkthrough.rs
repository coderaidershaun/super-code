//! Provides a complete offline application trial, to support mixed-provider releases
//! so that the real CLI, checks, session messages and Git lifecycle stay connected.

use std::fs;

use crate::support::job::packets_of;
use crate::support::streams::{agy_stream, codex_stream};
use crate::support::{Fake, assert_has, events};

const CHECKS: &str = r#"version: 1
good: word-count.sh prints the number of words read from standard input.
must:
  - id: M1
    check: Three words on two lines produce 3.
    run: test "$(printf 'red blue\n  green\n' | sh word-count.sh)" = 3
  - id: M2
    check: Empty input prints 0.
    run: test "$(sh word-count.sh </dev/null)" = 0
negotiable: []
"#;

/// These scripts stand in for what a model would do at its terminal. Both
/// the worker and the reviewer use the project's actual CLI in a worktree.
const ACT: &str = r#"set -eu
exec >>"$FAKE_STATE/trace" 2>&1
case "$SUPER_CODE_RUN" in
  4)
    while [ ! -f "$FAKE_STATE/sent" ] && kill -0 "$PPID" 2>/dev/null; do sleep 0.1; done
    super-code inbox | grep -q 'Cover empty input'
    super-code check pattern freehand --step 4 --reason 'one small CLI'
    super-code run --summary --tier standard --label 'Word counter' --skills code-comments \
      'Create word-count.sh with awk. Count words on stdin. Cover empty input.'
    super-code check run
    super-code check done
    ;;
  6)
    printf '%s\n' '# Count words in standard input, including an empty stream.' \
      "awk '{n += NF} END {print n+0}'" > word-count.sh
    ;;
  8)
    super-code clean plan 'Check the result independently' --concerns review
    test "$(printf 'one two' | sh word-count.sh)" = 2
    super-code clean outcome review done --reason 'Checked two words'
    echo reviewed > "$FAKE_STATE/reviewed"
    ;;
esac
"#;

fn project() -> Fake {
    let fake = Fake::without_vendor();
    fake.install("codex");
    fake.install("agy");
    fake.install_super_skills();
    // A real directory is needed for the inline decision skill.
    fs::create_dir(fake.path("state/git-commit")).unwrap();
    fake.set("git-commit/SKILL.md", "Use a short imperative subject.");
    fs::remove_file(fake.config_path("prompt")).unwrap();
    fake.stdout_of(&["init", "--profile", "codex-agy"]);
    fake.set("act", ACT);
    // The non-default profile must survive every separate CLI invocation.
    for (name, answer) in [
        ("stdout", r#"{"improve":false,"reasons":[]}"#),
        (
            "stdout-2",
            r#"{"orchestrators":[{"label":"Word counter"}]}"#,
        ),
        ("stdout-4", "Both required checks passed."),
        ("stdout-7", r#"{"subject":"Count words in standard input"}"#),
    ] {
        fake.set(name, &codex_stream(answer));
    }
    fake.set("stdout-6", &agy_stream("Wrote the CLI."));
    fake.set(
        "stdout-8",
        &agy_stream("Checked two words.").replace("hydrogen", "neon"),
    );
    fake
}

#[test]
fn a_mixed_job_builds_checks_reviews_and_delivers_a_working_application() {
    let fake = project();
    let request = "Build word-count.sh to count words in standard input, including empty input.";
    let profile = ["start", "--vendor", "codex", "--config", "codex-agy"];
    fake.super_code(&profile).arg(request).assert().success();
    fake.write_job("brief.md", request);
    let brief = ".super-code/jobs/1/brief.md";
    fake.stdout_of(&["orchestrators", "--brief-file", brief]);
    fake.packets("new");
    fake.write_job("o1/job.md", request);
    fake.write_job("o1/validation.yaml", CHECKS);
    let screen = fake.packets("ready");
    assert!(!screen.contains("claude/"), "{screen}");
    let packets = packets_of(&fake.packets("start"));
    let (run, tree) = &packets[0];
    assert_eq!(*run, 4);
    fake.stdout_of(&["message", "4", "Cover empty input."]);
    fake.set("sent", "yes");
    let result = fake.stdout_of(&["packets", "wait", "1", "--timeout", "120"]);
    let trace = || fs::read_to_string(fake.path("state/trace")).unwrap_or_default();
    assert!(result.contains("o1 status=done"), "{result}\n{}", trace());
    let receipt = events(&fake.stdout_of(&["inbox", "--peek", "4", "--all"]));
    assert!(receipt[0]["read_at"].is_string());
    assert!(tree.join("word-count.sh").is_file());
    assert!(!fake.project_file("word-count.sh").exists());

    fake.packets("merge");
    let report = fake.packets("verify");
    assert_has(&report, &["How would you like to finish job 1?"]);
    assert!(fake.path("state/reviewed").exists(), "{}", trace());
    assert!(!tree.exists());
    assert_eq!(fake.git("worktree list").lines().count(), 1);
    let sessions = events(&fake.stdout_of(&["sessions", "1"]));
    assert_eq!(sessions.len(), 8, "{sessions:?}");
    for (i, s) in sessions.iter().enumerate() {
        let vendor = if matches!(i, 5 | 7) { "agy" } else { "codex" };
        assert_eq!(s["vendor"], vendor, "session {}", i + 1);
        assert!(s["session_id"].is_string());
        assert_eq!(s["status"], "completed");
    }
    assert_eq!(sessions[4]["parent"], 4);
    assert_eq!(sessions[5]["parent"], 4);
    assert_eq!(sessions[6]["purpose"], "git-commit");
    assert_eq!(fake.record("6")["skills"][0], "code-comments");
    assert_eq!(fake.record("7")["skills"][0], "git-commit");
    fake.deliver("merge");
    for (args, expected) in [
        ("log -1 --format=%s", "Count words in standard input\n"),
        ("branch --list", "* main\n"),
        ("ls-files", "word-count.sh\n"),
        ("for-each-ref refs/super-code", ""),
    ] {
        assert_eq!(fake.git(args), expected, "git {args}");
    }
    assert!(!fake.path("work-super-code").exists());
    let mut cli = assert_cmd::Command::new("sh");
    cli.current_dir(fake.work()).arg("word-count.sh");
    cli.write_stdin("one two three four")
        .assert()
        .success()
        .stdout("4\n");
}
