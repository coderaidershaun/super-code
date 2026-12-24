//! Provides end-to-end tests of routing and prompt checks, to support safe
//! delegation so that changed profiles and untracked workers are visible.

use crate::support::job::{
    CONFIG, JOB_TEXT, VALIDATION, as_orchestrator, commit_base, edit_table, finish, hash_of,
    started, written,
};
use crate::support::{assert_has, stdout, streams::claude_stream};

#[test]
fn a_failed_prompt_check_blocks_only_its_job_until_a_successful_retry() {
    let fake = written(VALIDATION);
    fake.write_config(
        "prompt",
        "default: {base: {checks: {goal: [major, 'Goal?']}}}\nvendors: {}",
    );
    fake.set("stdout", &claude_stream("no verdict"));
    let failure = fake.refused(&["packets", "ready", "1"], 1);
    assert_has(&failure, &["prompt-fit-failed", "o1", "packets ready 1"]);
    assert!(fake.stdout_of(&["halt", "show"]).is_empty());
    fake.rejects(&["packets", "start", "1"], "not ready");
    fake.stdout_of(&["run", "--tier", "small", "--summary", "Other work"]);
    let before = fake.calls();
    fake.set(
        "stdout",
        &claude_stream(r#"{"improve":false,"reasons":[]}"#),
    );
    assert!(!hash_of(&fake.packets("ready")).is_empty());
    assert_eq!(fake.calls(), before + 2);
}

#[test]
fn packet_fits_are_locked_and_reused_only_while_all_inputs_match() {
    let fake = written(VALIDATION);
    let notes = "default: {base: {checks: {goal: [major, 'Goal?']}}}\nvendors: {}";
    fake.write_config("prompt", notes);
    let folder = std::fs::File::open(fake.job_file("")).unwrap();
    folder.try_lock().unwrap();
    let locked = "cannot lock the job folder";
    fake.rejects(&["packets", "ready", "1"], locked);
    let confirm = ["packets", "confirm", "1", "--hash", "abcd", "--said", "yes"];
    fake.rejects(&confirm, locked);
    drop(folder);

    let ready = |calls| {
        let screen = fake.packets("ready");
        assert_eq!(fake.calls(), calls);
        screen
    };
    let first = ready(2);
    assert_eq!(first, ready(2));
    let config = CONFIG.replacen("model: sonnet", "model: opus", 1);
    fake.write_config("default", &config);
    let changed = hash_of(&ready(4));
    assert_ne!(hash_of(&first), changed);
    fake.write_config("prompt", &notes.replace("Goal?", "Missing goal?"));
    assert_ne!(changed, hash_of(&ready(6)));
    fake.write_job("o1/fitted.md", "unreviewed instructions");
    ready(7);
    assert_eq!(fake.read_job("o1/fitted.md"), JOB_TEXT);
    let checker = config.replacen("model: haiku", "model: sonnet", 1);
    fake.write_config("default", &checker);
    let checked = hash_of(&ready(9));
    fake.write_config("other", &checker);
    let profile = fake.stdout_of(&["packets", "ready", "1", "--config", "other"]);
    assert_ne!(checked, hash_of(&profile));
    assert_eq!(fake.calls(), 11);
    fake.write_job("brief.md", "Changed scope.");
    assert_ne!(checked, hash_of(&fake.packets("ready")));
}

#[test]
fn secondary_routes_require_installed_skills_and_only_enabled_commit_skills_get_a_model() {
    let fake = written(VALIDATION);
    let fallback = "Commit subject: generated locally.";
    assert!(fake.packets("ready").contains(fallback));
    let fake = written(VALIDATION);
    fake.install_super_skills();
    let agent = "{ vendor: claude, model: haiku, effort: medium, skills: [] }";
    let purposes = "tier-challenger git-commit prompt-improve system-1";
    for purpose in purposes.split_whitespace() {
        let keep = CONFIG.lines().filter(|line| !line.starts_with(purpose));
        let prefix = keep.collect::<Vec<_>>().join("\n");
        let route = agent.replace("[]", "[missing-skill]");
        fake.write_config("default", &format!("{prefix}\n{purpose}: {route}"));
        fake.rejects(&["packets", "ready", "1"], "missing-skill");
        assert_eq!(fake.calls(), 0, "{purpose}");
    }
    let config = format!("{CONFIG}git-commit: {agent}\n");
    fake.write_config("default", &config);
    assert!(fake.packets("ready").contains(fallback));
    fake.write_config("default", &config.replace("[]", "[git-commit]"));
    let screen = fake.packets("ready");
    assert!(screen.contains("Commit subject: claude/haiku/medium [git-commit]."));
    assert!(!screen.contains(fallback));
}

#[test]
fn verification_reports_native_delegation_in_packet_and_job_runs() {
    let (fake, packets) = started(VALIDATION, &[]);
    fake.install("agy");
    let stream = r#"{"event":"step_update","step_update":{"step_index":1,"step_type":"subagent","state":"DONE","subagent_info":{"subagents":[{"role":"reader"}]}}}
{"event":"result","result":{"status":"SUCCESS","response":"read"}}
"#;
    fake.set("stdout", stream);
    let run = ["run", "--tier", "standard", "--vendor", "agy"];
    let model = ["--model", "gemini-4-hydrogen", "--role"];
    let packet = [&run[..], &model, &["reader", "List files"]].concat();
    stdout(as_orchestrator(&fake, "o1", packets[0].0, &packet));
    let mut critic = fake.super_code(&run);
    critic.args(model).args(["critic", "--summary", "Review"]);
    critic.env("SUPER_CODE_JOB", "1").assert().success();
    fake.set("stdout", &crate::support::streams::claude_stream("done"));
    fake.merge_work(&packets, "out.txt", "hello\n");
    let report = fake.packets("verify");
    for scope in ["o1", "job"] {
        let notice = format!("({scope} tier-standard) used its own sub-agent tool once");
        assert!(report.contains(&notice), "{report}");
    }
}

#[test]
fn blocking_one_packet_does_not_stop_the_other() {
    let fake = written(VALIDATION);
    let before = hash_of(&fake.packets("ready"));
    edit_table(&fake, &[("on_block: request", "on_block: packet")]);
    let screen = fake.packets("ready");
    assert_ne!(before, hash_of(&screen));
    assert!(screen.contains("stops only its packet."));
    commit_base(&fake);
    let packets = fake.start_job();
    let block = ["check", "block", "M1", "--reason", "missing tool"];
    let output = stdout(as_orchestrator(&fake, "o1", packets[0].0, &block));
    assert!(output.contains("Only this packet stops."));
    finish(&fake, "o2", &packets[1], "hello\n");
    let waited = fake.stdout_of(&["packets", "wait", "1", "--timeout", "5"]);
    let outcomes = ["o1 status=blocked", "o2 status=done_with_shortfalls"];
    assert_has(&waited, &outcomes);
    assert!(!waited.contains("Request 1 stopped"));
}
