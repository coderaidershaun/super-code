//! Provides complete offline application trials, to support routing presets
//! so that the real CLI, checks, session messages and Git lifecycle stay connected.

use std::fs;

use crate::support::job::packets_of;
use crate::support::streams::{agy_stream, claude_stream, codex_stream};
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
  8) sh -eu "$FAKE_STATE/inspect" ;;
  12) test "$(printf 'one two' | sh word-count.sh)" = 2 ;;
esac
"#;

const INSPECT: &str = r#"
    super-code clean plan 'Check the result independently' --concerns review
    super-code run --tier standard --concern ergonomics,commenting --summary 'Check the script and its opening'
    super-code clean outcome ergonomics nothing --reason 'The script uses a single word accumulator'
    super-code clean outcome commenting nothing --reason 'The shell opening identifies the input and purpose'
    super-code run --tier standard --concern review --summary 'Independently check two words on stdin'
    super-code clean outcome review done --reason 'Checked two words'
    echo reviewed > "$FAKE_STATE/reviewed"
"#;

fn reply(fake: &Fake, route: &str, turn: usize, answer: &str) {
    let stream = match route {
        "codex" => codex_stream(answer),
        "claude" => claude_stream(answer),
        "agy" => agy_stream(answer),
        _ => panic!("missing provider fixture for {route}"),
    };
    let stream = stream.replace("-0000-4000-8000-", &format!("-{turn:04}-4000-8000-"));
    fake.set(&format!("stdout-{turn}"), &stream);
}

fn inspections(fake: &Fake, check: &str, worker: &str, owner: usize) {
    for index in [owner + 1, owner + 3] {
        reply(fake, check, index, r#"{"improve":false,"reasons":[]}"#);
        reply(fake, worker, index + 1, "Checked the script.");
    }
}

fn project(init: &[&str], routes: &[&str; 8]) -> Fake {
    let fake = Fake::without_vendor();
    for vendor in routes {
        fake.install(vendor);
    }
    fake.install_inline_skills();
    fake.set("inspect", INSPECT);
    fs::remove_file(fake.config_path("prompt")).unwrap();
    if !init.contains(&"--profile") {
        fs::remove_file(fake.config_path("default")).unwrap();
    }
    fake.stdout_of(init);
    fake.set("act", ACT);
    for (index, route) in routes.iter().enumerate() {
        let turn = index + 1;
        let answer = match turn {
            2 => r#"{"orchestrators":[{"label":"Word counter"}]}"#,
            4 => "Both required checks passed.",
            6 => "Wrote the CLI.",
            7 => r#"{"subject":"Count words in standard input"}"#,
            8 => "Checked two words.",
            _ => r#"{"improve":false,"reasons":[]}"#,
        };
        reply(&fake, route, turn, answer);
    }
    inspections(&fake, routes[4], routes[5], 8);
    fake
}

#[test]
fn a_mixed_job_builds_checks_reviews_and_delivers_a_working_application() {
    deliver(
        &["init", "--profile", "codex-agy"],
        [
            "codex", "codex", "codex", "codex", "codex", "agy", "codex", "agy",
        ],
    );
    deliver(
        &["init"],
        [
            "claude", "claude", "claude", "codex", "claude", "codex", "codex", "agy",
        ],
    );
}

#[test]
fn every_single_provider_can_deliver_with_no_other_cli_installed() {
    for vendor in ["codex", "claude", "agy"] {
        deliver(&["init", &format!("--{vendor}")], [vendor; 8]);
    }
}

fn prepare(init: &[&str], routes: [&str; 8]) -> Fake {
    let fake = project(init, &routes);
    let request = "Build word-count.sh to count words in standard input, including empty input.";
    let mut profile = vec!["start", "--vendor", routes[3]];
    if init.contains(&"--profile") {
        profile.extend(["--config", "codex-agy"]);
    }
    fake.super_code(&profile).arg(request).assert().success();
    fake.write_job("brief.md", request);
    let brief = ".super-code/jobs/1/brief.md";
    fake.stdout_of(&["orchestrators", "--brief-file", brief]);
    fake.packets("new");
    fake.write_job("o1/job.md", request);
    fake.write_job("o1/validation.yaml", CHECKS);
    let screen = fake.packets("ready");
    if !routes.contains(&"claude") {
        assert!(!screen.contains("claude/"), "{screen}");
    }
    fake
}

fn deliver(init: &[&str], routes: [&str; 8]) {
    let fake = prepare(init, routes);
    let packets = packets_of(&fake.packets("start"));
    let (run, tree) = &packets[0];
    assert_eq!(*run, 4);
    fake.stdout_of(&["message", "4", "Cover empty input."]);
    fake.set("sent", "yes");
    fake.wait_for_runs_to_end();
    let result = fake.packets("wait");
    let trace = || fs::read_to_string(fake.path("state/trace")).unwrap_or_default();
    assert!(result.contains("o1 status=done"), "{result}\n{}", trace());
    let receipt = events(&fake.stdout_of(&["inbox", "--peek", "4", "--all"]));
    assert!(receipt[0]["read_at"].is_string());
    assert!(tree.join("word-count.sh").is_file());
    assert!(!fake.project_file("word-count.sh").exists());

    fake.packets("merge");
    let report = fake.packets("verify");
    assert_has(
        &report,
        &[
            "How would you like to finish job 1?",
            "The selected cleanup concerns are complete.",
            "Inspection ergonomics,commenting · run 10",
            "Inspection review · run 12",
        ],
    );
    assert!(fake.path("state/reviewed").exists(), "{}", trace());
    assert!(!tree.exists());
    assert_eq!(fake.git("worktree list").lines().count(), 1);
    let sessions = events(&fake.stdout_of(&["sessions", "1"]));
    let routes = [routes.as_slice(), &routes[4..6], &routes[4..6]].concat();
    assert_eq!(sessions.len(), 12, "{sessions:?}");
    for (i, s) in sessions.iter().enumerate() {
        assert_eq!(s["vendor"], routes[i], "session {}", i + 1);
        assert!(
            s["session_id"]
                .as_str()
                .unwrap()
                .contains(&format!("-{:04}-", i + 1))
        );
        assert_eq!(s["status"], "completed");
    }
    assert_eq!(sessions[4]["packet"], "o1");
    assert_eq!(sessions[4]["parent"], 4);
    assert_eq!(sessions[5]["parent"], 4);
    assert_eq!(sessions[6]["purpose"], "git-commit");
    assert_eq!(fake.record("6")["skills"][0], "code-comments");
    assert_eq!(fake.record("7")["skills"][0], "git-commit");
    assert_eq!(
        fake.record("10")["skills"],
        serde_json::json!(["code-names-and-types", "code-simplicity", "code-comments"])
    );
    assert_eq!(sessions[11]["role"], "critic");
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

#[test]
fn a_worker_can_finish_one_file_across_a_quota_reset_on_each_provider() {
    for (vendor, quota) in [
        (
            "codex",
            r#"{"type":"thread.started","thread_id":"worker-6"}
{"type":"turn.failed","error":{"code":"usage_limit_reached"}}"#,
        ),
        (
            "claude",
            r#"{"type":"result","session_id":"worker-6","is_error":true,"result":"rate limit exceeded"}"#,
        ),
        (
            "agy",
            r#"{"event":"result","result":{"status":"ERROR","conversation_id":"worker-6","error":{"code":"RESOURCE_EXHAUSTED"}}}"#,
        ),
    ] {
        let fake = prepare(&["init", &format!("--{vendor}")], [vendor; 8]);
        fake.set(
            "act",
            r#"set -eu
exec >>"$FAKE_STATE/trace" 2>&1
case "$SUPER_CODE_RUN" in
   4)
     super-code check pattern freehand --step 4 --reason 'one CLI'
     super-code run --summary --tier standard --label counter 'Count words' ;;
   6)
     printf '%s\n' '# Count words on standard input.' > word-count.sh ;;
   7)
     super-code sessions > "$FAKE_STATE/directory"
     super-code show 6 --events
     super-code run --resume 6 --summary 'Keep the comment and finish the script'
     super-code check done ;;
   9)
     grep -q '^# Count words' word-count.sh
     echo "awk '{n += NF} END {print n+0}'" >> word-count.sh ;;
  11) sh -eu "$FAKE_STATE/inspect" ;;
  15) test "$(printf 'one two' | sh word-count.sh)" = 2 ;;
esac"#,
        );
        let original = fake.read_state("stdout-6");
        let session = original.split('"').find(|s| s.contains("-0006-")).unwrap();
        fake.set("stdout-10", &fake.read_state("stdout-7"));
        fake.set("stdout-11", &fake.read_state("stdout-8"));
        fake.set("stdout-9", &original.replace(session, "worker-6"));
        fake.set("stdout-8", &fake.read_state("stdout-5"));
        fake.set("stdout-7", &fake.read_state("stdout-4"));
        fake.set("stdout-6", quota);
        inspections(&fake, vendor, vendor, 11);
        let first = fake.start_job();
        let paused = fake.packets("wait");
        assert_has(&paused, &["o1 status=paused", "worker-6", "capacity"]);
        // A new shell has since changed the default for future jobs.
        fake.stdout_of(&["init"]);
        let second = fake.start_job();
        assert_eq!(first[0].1, second[0].1);
        let result = fake.packets("wait");
        assert!(
            result.contains("o1 status=done"),
            "{vendor} {result}\n{}",
            fake.read_state("trace")
        );
        let history = events(&fake.read_state("directory"));
        assert_eq!(history[5]["session_id"], "worker-6");
        assert_eq!(history[6]["resumed_from"], 4);
        assert!(fake.call(9).0.iter().any(|arg| arg == "worker-6"));
        fake.packets("merge");
        fake.packets("verify");
        fake.deliver("merge");
        let runs = events(&fake.stdout_of(&["sessions", "1"]));
        assert_eq!(runs.len(), 15, "{vendor} {runs:?}");
        assert!(runs.iter().all(|run| run["vendor"] == vendor));
        assert_eq!(runs[8]["parent"], 7);
        assert_eq!(runs[8]["resumed_from"], 6);
        assert_eq!(runs[8]["session_id"], "worker-6");
        let script = fake.read("word-count.sh");
        assert_eq!(script.lines().count(), 2, "{script}");
        assert_cmd::Command::new("sh")
            .current_dir(fake.work())
            .arg("word-count.sh")
            .write_stdin("one two\nthree four")
            .assert()
            .success()
            .stdout("4\n");
    }
}
