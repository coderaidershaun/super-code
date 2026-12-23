//! Provides mixed-vendor job scenarios, to support delegation so that workers,
//! continuations and the final commit use the selected profile and skills.

use crate::support::job::{CONFIG, VALIDATION, merged};
use crate::support::streams::{agy_stream, claude_stream, codex_stream};
use crate::support::{Fake, assert_has, events, only, stderr_of, stdout};
use serde_json::{Value, json};

#[test]
fn workers_cannot_skip_the_check_and_resume_preserves_vendor_and_constraints() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    let worker = |args: &[&str]| {
        let mut cmd = fake.super_code(args);
        cmd.env("SUPER_CODE_RUN", "42").env("SUPER_CODE_JOB", "3");
        cmd.env("SUPER_CODE_CONFIG", "mixed");
        cmd
    };
    let profile = "system-1: {vendor: codex, model: gpt-6-luna, effort: high}
prompt-improve: {vendor: agy, model: gemini-4-neon, effort: medium}
tier-small: {vendor: claude, model: haiku, effort: low}";
    let notes = "texts: {check: 'Return the evidence.'}
default: {base: {checks: {goal: [major, Is the outcome unclear?]}}}
vendors: {claude: {base: {append: [check]}}}";
    fake.write_config("mixed", profile);
    fake.write_config("prompt", notes);
    let sort = "Make the sort stable.";
    let args = ["run", "--tier", "small", "--fit-prompt", "none", sort];
    let message = stderr_of(worker(&args).assert().failure().get_output());
    assert_has(&message, &["No worker was launched", "codex"]);
    assert_eq!(fake.calls(), 0);

    fake.install("codex");
    fake.install("agy");
    let check = codex_stream(r#"{"improve":true,"reasons":["goal"]}"#);
    let improved = "Make the sort stable. Equal items keep their order.";
    for (turn, prompt) in [(1, improved), (4, "Push it.")] {
        let rewrite = json!({"prompt":prompt, "changes":[], "unresolved":[]});
        fake.set(&format!("stdout-{turn}"), &check);
        let reply = agy_stream(&rewrite.to_string());
        fake.set(&format!("stdout-{}", turn + 1), &reply);
    }
    let run = |args: &[&str]| only(&events(&stdout(worker(args))), "started").clone();
    let first = run(&args);
    assert_eq!(first["run"], 3);
    assert_eq!(first["prompt_fit"]["how"], "improved");
    let text = "Equal items keep their order.\n\nReturn the evidence.";
    assert_has(&fake.stdin(), &[text, "super-code inbox"]);
    assert!(fake.environment().contains("SUPER_CODE_CONFIG=mixed"));
    assert!(fake.args().unwrap().contains(&"Agent,Task".to_owned()));
    let second = run(&["run", "--resume", "3", "Never push."]);
    assert_eq!(second["run"], 6);
    assert_eq!(second["resumed_from"], 3);
    assert_eq!(second["prompt_fit"]["how"], "kept");
    assert!(fake.stdin().contains("Never push."));
    assert_eq!(fake.calls(), 6);
    for i in 0..6 {
        let record = fake.record(&(i + 1).to_string());
        assert_eq!(record["vendor"], ["codex", "agy", "claude"][i % 3]);
        assert_eq!(record["job"], "3");
        assert_eq!(record["config"], "mixed");
        assert_eq!(record["parent"], 42);
    }
}

#[test]
fn a_lead_profile_survives_separate_commands() {
    let fake = Fake::without_vendor();
    fake.install_super_skills();
    let lean = "code-lead: {vendor: codex, model: gpt-6-luna, effort: high, skills: [test-tdd]}
system-1: {vendor: codex, model: gpt-6-luna, effort: medium}";
    fake.write_config("lean", lean);
    fake.install("codex");
    let answer = r#"{"orchestrators":[{"label":"Greeting"}]}"#;
    fake.set("stdout", &codex_stream(answer));
    let brief = "Print a greeting.";
    fake.stdout_of(&["start", "--vendor", "codex", "--config", "lean", brief]);
    let lead: Value = serde_json::from_str(&fake.read_job("lead.json")).unwrap();
    assert_eq!(lead["skills"], json!(["test-tdd"]));
    fake.write_job("brief.md", brief);
    let brief_path = ".super-code/jobs/1/brief.md";
    fake.stdout_of(&["orchestrators", "--brief-file", brief_path]);
    assert_eq!(fake.record("1")["config"], "lean");
    fake.packets("new");
    fake.write_packet("o1", VALIDATION);
    fake.packets("ready");
    assert_eq!(fake.read_job("config-name.txt").trim(), "lean");
}

#[test]
fn commit_skills_follow_config_order_and_cannot_replace_recorded_validation() {
    let fake = merged(VALIDATION, &[]);
    let agent = "{vendor: claude, model: haiku, effort: low, skills: [git-commit, code-comments]}";
    fake.write_config("default", &format!("{CONFIG}git-commit: {agent}\n"));
    fake.install_super_skills();
    let skills = ["git-commit", "code-comments"];
    for name in skills {
        std::fs::create_dir(fake.path("state").join(name)).unwrap();
        fake.set(&format!("{name}/SKILL.md"), &format!("Apply {name}."));
    }
    let answer = r#"{"subject":"Write a short greeting"}"#;
    fake.set("stdout", &claude_stream(answer));
    fake.verify_has("Subject by git-commit run");
    let ids = fake.query::<i64>("SELECT id FROM run WHERE purpose='git-commit'");
    assert_eq!(ids.len(), 1);
    let record = fake.record(&ids[0].to_string());
    assert_eq!(record["skills"], json!(skills));
    let prompt = record["prompt"].as_str().unwrap();
    let (_, rest) = prompt.split_once("Apply git-commit.").unwrap();
    assert!(rest.contains("Apply code-comments.") && prompt.contains("out.txt"));
    let log = fake.git("log --all --format=%B");
    assert!(log.contains("Write a short greeting\n\nValidated by super-code, job 1"));
}

#[test]
fn decisions_inherit_the_packet_and_end_when_the_lead_stops_the_job() {
    let (fake, packets) = crate::support::job::started(VALIDATION, &[]);
    let packet = fake.job_file("o1");
    let owner = packets[0].0.to_string();
    let env = [
        ("SUPER_CODE_PACKET", packet.to_str().unwrap()),
        ("SUPER_CODE_RUN", owner.as_str()),
        ("SUPER_CODE_JOB", "1"),
    ];
    fake.set("hold", "");
    let args = [
        "decision",
        "--prompt",
        "Decide",
        "--format",
        "{}",
        "--timeout",
        "6",
    ];
    let mut worker = fake.spawn_with(&args, &env);
    crate::support::wait_until("decision is registered", || {
        events(&fake.stdout_of(&["sessions", "1"])).len() == 3
    });
    fake.packets("stop");
    assert!(!worker.wait().unwrap().success());
    fake.release();
    assert_eq!(fake.record("3")["packet"], "o1");
    assert_eq!(fake.record("3")["status"], "killed");
    let trace = fake.stdout_of(&["show", "3", "--events"]);
    assert!(trace.contains("stopped by super-code"), "{trace}");
    let mut late = fake.super_code(&args);
    late.envs(env);
    crate::support::rejected(late, "stopped");
    assert_eq!(fake.calls(), 3);
}
