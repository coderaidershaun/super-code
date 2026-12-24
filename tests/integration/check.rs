//! Provides scenarios for checks, evidence and escalation, to support verifiable completion
//! so that only the orchestrator judges work and the CLI enforces each must.

use assert_cmd::Command;
use super_code::config::policy::{built_in, choose_steps};

use crate::support::job::{
    VALIDATION, as_orchestrator, commit_base, edit_table, packets_of, ready,
};
use crate::support::streams::claude_stream;
use crate::support::{Fake, assert_has, rejected, stderr_of, stdout};

fn check(fake: &Fake, args: &[&str]) -> Command {
    fake.in_packet("o1", &[&["check"], args].concat())
}

fn said(fake: &Fake, args: &[&str]) -> String {
    let mut text = stdout(check(fake, args));
    if let Some(meter) = text.rfind("meter: ") {
        text.truncate(meter);
    }
    text
}

#[test]
fn commands_check_exit_output_and_timeout_and_meter_only_ended_runs() {
    let commands = r#"
  - { id: M2, check: "`seq` counts to 2000.", run: seq 1 2000,
      expect: { output_has: ['2000'], output_lacks: [hullo] } }
  - { id: M3, check: "`sleep` ends within a second.", run: sleep 30, timeout_s: 1 }
  - { id: M4, check: "`echo` says no hullo.", run: echo hullo, expect: { output_lacks: [hullo] } }
  - { id: M5, check: "`echo` says bye.", run: echo hi; exit 4, expect: { exit: 4, output_has: [bye] } }
"#;
    let fake = ready(&VALIDATION.replace("negotiable:", &format!("{commands}negotiable:")));
    assert_has(
        &said(&fake, &["run"]),
        &[
            "M2 pass\n",
            "M3 fail: timed out after 1 s\n",
            "M4 fail: the output has `hullo`\n",
            "M5 fail: the output lacks `bye`\n",
        ],
    );
    let usage = r#""result":"done","usage":{"input_tokens":2500000,"output_tokens":4500}"#;
    fake.set(
        "stdout",
        &claude_stream("done").replace(r#""result":"done""#, usage),
    );
    stdout(fake.in_packet("o1", &["run", "--purpose", "ask-claude", "x"]));
    let metered = stdout(check(&fake, &["run", "M2"]));
    assert_has(
        &metered,
        &["· 1 runs (0 running) · 2.5M tokens in, 4k out (ended runs) · "],
    );
}

#[test]
fn only_the_orchestrator_can_judge_a_non_command_with_locatable_evidence() {
    let fake = ready(VALIDATION);
    assert!(said(&fake, &["run"]).starts_with("M1 fail: exit 2 (expected 0)\n"));
    fake.write("out.txt", "hello\n");
    assert_eq!(said(&fake, &["run", "M1"]), "M1 pass\n");
    let listed = said(&fake, &["list"]);
    assert!(listed.starts_with("id=M1 level=must kind=run result=pass "));
    assert_has(&listed, &["id=N1 level=negotiable kind=observe result=- "]);
    fake.rejects(&["check", "list"], "no packet");
    let worker = ["check", "fail", "N1", "--reason", "no notes"];
    let judge = as_orchestrator(&fake, "o1", 5, &worker);
    rejected(judge, "only the orchestrator of this packet");
    let reject = |args: &[&str], why: &str| rejected(check(&fake, args), why);
    reject(&["run", "N1"], "N1 has no command");
    reject(&["run", "M2"], "there is no check M2");
    let evidence = "notes.md:1 names the file";
    let pass = |id: &str, text: &str| check(&fake, &["pass", id, "--evidence", text]);
    rejected(
        pass("M1", "`out.txt` has it"),
        "super-code runs this check: super-code check run M1",
    );
    rejected(pass("M2", evidence), "there is no check M2");
    rejected(pass("N1", "I read it"), "the evidence names no place");
    rejected(pass("N1", evidence), "no path the evidence names exists");
    reject(
        &["fail", "M1", "--reason", "hard"],
        "M1 is a must: fix it, or block it",
    );
    reject(
        &["fail", "N1", "--reason", " "],
        "give the reason it cannot be met",
    );
    reject(&["block", "N1", "--reason", "hard"], "N1 is a negotiable");
    reject(&["block", "M2", "--reason", "hard"], "there is no check M2");
    fake.write("notes.md", "out.txt\n");
    assert_eq!(stdout(pass("N1", evidence)), "N1 pass recorded\n");
    said(&fake, &["done"]);
    assert_has(&fake.packets("show"), &["o1 status=done\n"]);
}

#[test]
fn done_requires_passing_musts_and_a_record_for_each_negotiable() {
    let fake = ready(VALIDATION);
    let failure = check(&fake, &["done"]).assert().code(1);
    assert!(stderr_of(failure.get_output()).ends_with(
        "error: Not done. Open musts: M1 (fail: exit 2 (expected 0)). N1 has no record. Fix \
         them, or block a must that cannot be met. Then run super-code check done again.\n"
    ));
    fake.write("out.txt", "hello\n");
    rejected(check(&fake, &["done"]), "N1 has no record");
    said(
        &fake,
        &["fail", "N1", "--reason", "the brief names no notes file"],
    );
    assert!(said(&fake, &["done"]).ends_with(
        "Done. All musts pass. Negotiables not met: N1.\nEnd your turn now with your report.\n"
    ));
    assert_has(&fake.packets("show"), &["o1 status=done_with_shortfalls\n"]);
    rejected(
        check(&fake, &["run"]),
        "packet o1 is done_with_shortfalls; it records nothing more",
    );
}

#[test]
fn blocked_packets_stop_recording_but_validation_faults_stay_local() {
    let fake = ready(VALIDATION);
    assert_eq!(
        said(&fake, &["block", "M1", "--reason", "grep is gone"]),
        "M1 is blocked. The request stops. Stop now, and end with the reason.\n"
    );
    rejected(
        check(&fake, &["pass", "N1", "--evidence", "x.md"]),
        "is blocked",
    );

    for reason in ["validation-changed", "packet-missing"] {
        let fake = ready(VALIDATION);
        let path = fake.job_file("o1/validation.yaml");
        if reason == "packet-missing" {
            std::fs::remove_file(path).unwrap();
        } else {
            std::fs::write(path, VALIDATION.replace("hello", "hullo")).unwrap();
        }
        let failure = check(&fake, &["list"]).assert().code(1);
        assert_has(&stderr_of(failure.get_output()), &[reason, "check restore"]);
        assert_eq!(fake.stdout_of(&["halt", "show"]), "");
        fake.in_packet("o2", &["check", "run"]).assert().success();
        assert_has(&said(&fake, &["restore"]), &["restored", "validation.yaml"]);
        assert_eq!(fake.read_job("o1/validation.yaml"), VALIDATION);
        assert_has(&said(&fake, &["list"]), &["id=M1"]);
        if reason == "validation-changed" {
            let hash = super_code::packets::sha256(VALIDATION.replace("hello", "hullo").as_bytes());
            assert_eq!(
                fake.read_job(&format!("o1/validation-{hash}.yaml")),
                VALIDATION.replace("hello", "hullo")
            );
        }
    }
}

#[test]
fn pattern_changes_keep_the_prior_choice_and_the_reviewed_policy() {
    let fake = ready(VALIDATION);
    commit_base(&fake);
    fake.set("sleep", "900");
    let run = packets_of(&fake.packets("start"))[0].0;
    let freehand = ["pattern", "freehand", "--step", "4", "--reason", "one part"];
    rejected(check(&fake, &freehand), "only the orchestrator");
    let pattern = |args: &[&str]| as_orchestrator(&fake, "o1", run, &[&["check"], args].concat());
    let free =
        |step: &str, why: &str| pattern(&["pattern", "freehand", "--step", step, "--reason", why]);
    let unknown =
        "step 9 is not a step of `## Choose` in policy.md; its steps are 1, 2, 3, 4, 5, 6, 7";
    rejected(free("9", "one part"), unknown);
    rejected(
        free("4", &"x".repeat(161)),
        "the reason has 161 characters; at most 160",
    );
    pattern(&freehand).assert().success();
    let mut fan = pattern(&["pattern", "fan-out", "--add", "critic"]);
    fan.args(["--step", "2", "--reason", "two parts"]);
    assert_eq!(stdout(fan), "pattern fan-out+critic recorded\n");
    let row = fake.query::<String>("SELECT decision FROM packet WHERE id = 'o1'");
    let decision: serde_json::Value = serde_json::from_str(&row[0]).unwrap();
    assert_eq!(decision["pattern"]["step"], 2);
    assert_eq!(
        decision["pattern"]["step_text"],
        choose_steps(built_in())[1].1
    );
    assert_eq!(decision["history"][0]["pattern"], "freehand");
    assert_eq!(decision["history"][0]["step"], 4);
    let policy = "SELECT policy.text FROM job JOIN policy ON policy.hash = job.policy_hash";
    assert_eq!(fake.query::<String>(policy), [built_in()]);
    let outcome = "SELECT json_array(pattern,step,adds,rounds,orchestrators)
                   FROM packet_outcome WHERE packet='o1'";
    let expected = r#"["fan-out",2,"[\"critic\"]",0,1]"#;
    assert_eq!(fake.query::<String>(outcome), [expected]);
    let watch = fake.stdout_of(&["watch", "--once"]);
    assert_has(
        &watch,
        &[&format!("run={run} "), "pattern=fan-out adds=critic"],
    );
    assert_eq!(fake.packets("stop"), "stopped job=1 packets=o1,o2\n");
    let waited = fake.stdout_of(&["packets", "wait", "1", "--timeout", "120"]);
    assert_has(
        &waited,
        &[
            "Request 1 stopped by the person.",
            "super-code sessions 1",
            &format!("run={run} "),
            "session=",
        ],
    );
    fake.wait_for_runs_to_end();
}

#[test]
fn only_changed_work_advances_the_ladder_and_round_five_stops_the_request() {
    // Output from the check itself must not count as new work.
    let fake = ready(&VALIDATION.replace("run: grep", "run: date +%s%N >> check.log; grep"));
    commit_base(&fake);
    for rung in 1..=5 {
        fake.write("out.txt", format!("attempt {rung}\n"));
        let report = stdout(check(&fake, &["run"]));
        if rung == 5 {
            assert_has(&report, &["M1 is blocked. The request stops."]);
            assert!(!report.contains("rung 5"));
            break;
        }
        let unit = if rung == 1 {
            "round"
        } else {
            "rounds in a row"
        };
        let advice = format!(
            "M1 failed {rung} {unit}: take rung {rung} of the ladder, `## Choose` step 7 of the policy.\n"
        );
        assert_has(&report, &[&advice]);
        if rung == 1 {
            assert_has(&report, &["· round 1\n"]);
            let repeated = said(&fake, &["run"]);
            assert_has(
                &repeated,
                &["Not counted: the work has not changed since round 1.\n"],
            );
        }
        if rung == 2 {
            stdout(fake.in_packet("o1", &["run", "--purpose", "ask-claude", "Try harder."]));
        }
    }
    let steps = "SELECT concat_ws(' ',round,check_id,rung,taken_by) FROM step_up ORDER BY id";
    assert_eq!(
        fake.query::<String>(steps),
        ["2 M1 2 1", "3 M1 3", "4 M1 4"]
    );
    let judged = "SELECT after_run FROM check_record WHERE check_id='M1' ORDER BY id";
    let expected = [None, None, None, Some(1), Some(1), Some(1), Some(1)];
    assert_eq!(fake.query::<Option<i64>>(judged), expected);
    assert_has(
        &fake.packets("show"),
        &[
            "o1 status=blocked\n   M1 blocked (cli, work): blocked by super-code: failed 5 rounds in a row\n",
            "o2 status=stopped\n",
        ],
    );
    assert_has(
        &fake.packets("wait"),
        &[
            "Request 1 stopped: o1 \"Hello file\" cannot meet M1 `out.txt` holds the word hello.\n\
             Reason: failed 5 rounds in a row   (by super-code: failed 5 rounds in a row)\nStopped: o2 \"Notes\".",
        ],
    );
    rejected(
        fake.in_packet("o2", &["run", "--purpose", "ask-claude", "x"]),
        "packet o2 of job 1 is stopped; it starts nothing more",
    );
}

#[test]
fn on_block_packet_keeps_other_packets_running() {
    let fake = ready(VALIDATION);
    edit_table(&fake, &[("on_block: request", "on_block: packet")]);
    fake.packets("ready");
    said(&fake, &["block", "M1", "--reason", "grep is gone"]);
    let shown = fake.packets("show");
    assert!(shown.contains("o1 status=blocked\n") && !shown.contains("o2 status=stopped"));
    fake.in_packet("o2", &["check", "run"]).assert().success();
}
