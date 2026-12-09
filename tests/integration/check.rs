//! Provides the tests of `super-code check` — its command checks, the judgements only an
//! orchestrator records, the ladder's rungs, the block and a packet's end — to support a
//! result no agent's word alone can pass so that a packet is done only when every must passes.

use std::fs;

use serde_json::json;
use super_code::config::policy::{built_in, choose_steps};

use crate::support::job::{
    VALIDATION, as_orchestrator, commit_base, edit_table, packets_of, ready,
};
use crate::support::streams::claude_stream;
use crate::support::{Fake, stderr_of};

/// `super-code check <args>` in packet `packet`, and what it printed on
/// stdout and stderr.
fn check(fake: &Fake, packet: &str, args: &[&str]) -> (Option<i32>, String) {
    let output = fake
        .super_code(&[&["check"], args].concat())
        .env(
            "SUPER_CODE_PACKET",
            fake.project_file(&format!(".super-code/jobs/1/{packet}")),
        )
        .output()
        .expect("super-code runs");
    let text = String::from_utf8_lossy(&output.stdout).into_owned() + &stderr_of(&output);
    (output.status.code(), text)
}

/// What a check that succeeds printed before its meter line.
fn said(fake: &Fake, args: &[&str]) -> String {
    let (code, text) = check(fake, "o1", args);
    assert_eq!(code, Some(0), "check {args:?}: {text}");
    text.rsplit_once("meter: ")
        .map_or(text.clone(), |(before, _)| before.to_owned())
}

/// What a check that is refused said.
fn refused(fake: &Fake, args: &[&str]) -> String {
    let (code, text) = check(fake, "o1", args);
    assert_eq!(code, Some(1), "check {args:?} is refused: {text}");
    text
}

/// Command checks of each way a command can pass or fail.
const COMMANDS: &str = "\
version: 1
good: The file `out.txt` says hello.
must:
  - id: M1
    check: \"`out.txt` holds the word hello.\"
    run: grep -q hello out.txt
  - id: M2
    check: \"`seq` counts to 2000.\"
    run: seq 1 2000
    expect: { output_has: ['2000'], output_lacks: [hullo] }
  - id: M3
    check: \"`sleep` ends within a second.\"
    run: sleep 30
    timeout_s: 1
  - id: M4
    check: \"`echo` says no hullo.\"
    run: echo hullo
    expect: { output_lacks: [hullo] }
  - id: M5
    check: \"`echo` says bye.\"
    run: echo hi; exit 4
    expect: { exit: 4, output_has: [bye] }
";

#[test]
fn super_code_runs_the_command_checks_and_only_the_orchestrator_records_a_placed_judgement() {
    // A command check is run by super-code, and its failure is shown.
    let fake = ready(VALIDATION);
    let failed = said(&fake, &["run"]);
    assert!(
        failed.starts_with("M1 fail: exit 2 (expected 0)\n"),
        "a failing command: {failed}"
    );
    fs::write(fake.project_file("out.txt"), "hello\n").expect("work");
    assert_eq!(
        said(&fake, &["run", "M1"]),
        "M1 pass\n",
        "a passing command"
    );
    let listed = said(&fake, &["list"]);
    assert!(
        listed.starts_with("id=M1 level=must kind=run result=pass ")
            && listed.contains("id=N1 level=negotiable kind=observe result=- "),
        "check list: {listed}"
    );

    // A command's exit, output, and time are each judged.
    let commands = ready(COMMANDS);
    let ran = said(&commands, &["run"]);
    for line in [
        "M2 pass\n",
        "M3 fail: timed out after 1 s\n",
        "M4 fail: the output has `hullo`\n",
        "M5 fail: the output lacks `bye`\n",
    ] {
        assert!(
            ran.contains(line),
            "the command checks name `{line}`:\n{ran}"
        );
    }

    // The meter counts the tokens of the packet's runs that ended.
    commands.set(
        "stdout",
        &(claude_stream("done").replace(
            "\"result\":\"done\"",
            "\"result\":\"done\",\"usage\":{\"input_tokens\":2500000,\"output_tokens\":4500}",
        )),
    );
    commands
        .super_code(&["run", "--purpose", "ask-claude", "x"])
        .env(
            "SUPER_CODE_PACKET",
            commands.project_file(".super-code/jobs/1/o1"),
        )
        .assert()
        .success();
    let (_, metered) = check(&commands, "o1", &["run", "M2"]);
    assert!(
        metered.contains("· 1 runs (0 running) · 2.5M tokens in, 4k out (ended runs) · "),
        "the meter: {metered}"
    );

    // No agent records a command check, or a judgement without a place.
    let command = refused(&fake, &["pass", "M1", "--evidence", "`out.txt` has it"]);
    assert!(
        command.contains("super-code runs this check: super-code check run M1"),
        "pass of a command: {command}"
    );
    let no_anchor = refused(
        &fake,
        &["pass", "N1", "--evidence", "I read it and it is fine"],
    );
    assert!(
        no_anchor.contains("the evidence names no place"),
        "evidence with no place: {no_anchor}"
    );
    let no_file = refused(
        &fake,
        &["pass", "N1", "--evidence", "notes.md:1 names the file"],
    );
    assert!(
        no_file.contains("no path the evidence names exists"),
        "evidence of no file: {no_file}"
    );
    let worker = fake
        .super_code(&["check", "fail", "N1", "--reason", "no notes"])
        .env(
            "SUPER_CODE_PACKET",
            fake.project_file(".super-code/jobs/1/o1"),
        )
        .env("SUPER_CODE_RUN", "5")
        .output()
        .expect("check");
    assert!(
        stderr_of(&worker).contains("only the orchestrator of this packet"),
        "a worker judges: {}",
        stderr_of(&worker)
    );
    let outside = fake.refused(&["check", "list"], 1);
    assert!(
        outside.contains("no packet"),
        "check outside a packet: {outside}"
    );

    // The levels decide what may fail and what may be blocked.
    let fail_must = refused(&fake, &["fail", "M1", "--reason", "hard"]);
    assert!(
        fail_must.contains("M1 is a must: fix it, or block it"),
        "fail of a must: {fail_must}"
    );
    let block_negotiable = refused(&fake, &["block", "N1", "--reason", "hard"]);
    assert!(
        block_negotiable.contains("N1 is a negotiable"),
        "block of a negotiable: {block_negotiable}"
    );

    // Done is refused while a must is open or a negotiable has no record.
    let fresh = ready(VALIDATION);
    assert!(
        refused(&fresh, &["done"]).ends_with(
            "error: Not done. Open musts: M1 (fail: exit 2 (expected 0)). N1 has no record. Fix \
         them, or block a must that cannot be met. Then run super-code check done again.\n"
        ),
        "done with a must open"
    );
    fs::write(fake.project_file("notes.md"), "out.txt\n").expect("notes");
    assert_eq!(
        said(
            &fake,
            &["pass", "N1", "--evidence", "notes.md:1 names the file"]
        ),
        "N1 pass recorded\n",
        "a placed judgement"
    );
    fs::write(fresh.project_file("out.txt"), "hello\n").expect("work");
    assert!(
        refused(&fresh, &["done"]).contains("N1 has no record"),
        "done with N1 unrecorded"
    );
    said(
        &fresh,
        &["fail", "N1", "--reason", "the brief names no notes file"],
    );
    assert!(
        said(&fresh, &["done"]).ends_with(
            "Done. All musts pass. Negotiables not met: N1.\nEnd your turn now with your report.\n"
        ),
        "done once every must passes"
    );
    assert!(
        fresh
            .stdout_of(&["packets", "show", "1"])
            .contains("o1 status=done_with_shortfalls\n"),
        "the packet is done with shortfalls"
    );
    assert!(
        refused(&fresh, &["run"])
            .contains("packet o1 is done_with_shortfalls; it records nothing more"),
        "a done packet records nothing more"
    );

    // A blocked must ends the packet.
    let blocking = ready(VALIDATION);
    assert_eq!(
        said(
            &blocking,
            &["block", "M1", "--reason", "grep is not installed"]
        ),
        "M1 is blocked. The request stops. Stop now, and end with the reason.\n",
        "block of a must"
    );
    assert!(
        refused(&blocking, &["pass", "N1", "--evidence", "x.md"]).contains("is blocked"),
        "after a block"
    );

    // A validation changed after the screen halts all work.
    let changed = ready(VALIDATION);
    let path = changed.project_file(".super-code/jobs/1/o1/validation.yaml");
    fs::write(&path, VALIDATION.replace("hello", "hullo")).expect("edit");
    let (code, text) = check(&changed, "o1", &["list"]);
    assert!(
        code == Some(3) && text.starts_with("super-code HALT: validation-changed: "),
        "a changed validation: {text}"
    );

    // Only a running orchestrator records its pattern, by a step of the policy's
    // `## Choose`, and watch shows it; an earlier pattern is kept.
    let fake = ready(VALIDATION);
    commit_base(&fake);
    fake.set("sleep", "900");
    let started = packets_of(&fake.stdout_of(&["packets", "start", "1"]));
    let orchestrator = started[0].0.to_string();
    let by_other = fake
        .super_code(&[
            "check", "pattern", "freehand", "--step", "4", "--reason", "one part",
        ])
        .env(
            "SUPER_CODE_PACKET",
            fake.project_file(".super-code/jobs/1/o1"),
        )
        .output()
        .expect("check pattern");
    assert!(
        stderr_of(&by_other).contains("only the orchestrator"),
        "a pattern recorded by another: {}",
        stderr_of(&by_other)
    );
    let pattern = |args: &[&str]| {
        let output = as_orchestrator(
            &fake,
            "o1",
            started[0].0,
            &[&["check", "pattern"], args].concat(),
        )
        .output()
        .expect("check pattern");
        String::from_utf8_lossy(&output.stdout).into_owned() + &stderr_of(&output)
    };
    let long = "x".repeat(161);
    let refused = [
        pattern(&["freehand", "--step", "9", "--reason", "one part"]),
        pattern(&["freehand", "--step", "4", "--reason", &long]),
    ];
    assert!(
        refused[0].contains(
            "step 9 is not a step of `## Choose` in policy.md; its steps are 1, 2, 3, 4, 5, 6, 7"
        ) && refused[1].contains("the reason has 161 characters; at most 160"),
        "a step the policy lacks, and a long reason: {refused:?}"
    );
    pattern(&["freehand", "--step", "4", "--reason", "one part"]);
    let fan_out = [
        "fan-out",
        "--add",
        "critic",
        "--step",
        "2",
        "--reason",
        "two parts",
    ];
    assert_eq!(
        pattern(&fan_out),
        "pattern fan-out+critic recorded\n",
        "the orchestrator records its pattern"
    );
    // The store keeps the earlier pattern, the policy the job started under, and
    // one row of the packet's outcome.
    let store = rusqlite::Connection::open(fake.path("store/runs.db")).expect("store");
    let decision: String = store
        .query_row("SELECT decision FROM packet WHERE id = 'o1'", [], |row| {
            row.get(0)
        })
        .expect("the decision");
    let decision: serde_json::Value = serde_json::from_str(&decision).expect("json");
    assert_eq!(
        (
            &decision["pattern"]["step"],
            &decision["pattern"]["step_text"],
            &decision["history"][0]["pattern"],
            &decision["history"][0]["step"],
        ),
        (
            &json!(2),
            &json!(choose_steps(built_in())[1].1),
            &json!("freehand"),
            &json!(4)
        ),
        "the step with its text, and the earlier pattern kept:\n{decision}"
    );
    // The project has no policy.md of its own, so it works by the built-in one.
    let policy = built_in();
    let kept: String = store
        .query_row(
            "SELECT policy.text FROM job JOIN policy ON policy.hash = job.policy_hash",
            [],
            |row| row.get(0),
        )
        .expect("the job's policy");
    assert_eq!(kept, policy, "the job keeps the policy it started under");
    let outcome: (String, i64, String, i64, i64) = store
        .query_row(
            "SELECT pattern, step, adds, rounds, orchestrators FROM packet_outcome \
             WHERE packet = 'o1'",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .expect("the packet's outcome");
    assert_eq!(
        outcome,
        ("fan-out".to_owned(), 2, "[\"critic\"]".to_owned(), 0, 1),
        "the packet's outcome, joined by its key"
    );
    let watched = fake.stdout_of(&["watch", "--once"]);
    assert!(
        watched.contains(&format!("run={orchestrator} "))
            && watched.contains("pattern=fan-out adds=critic"),
        "watch shows the pattern:\n{watched}"
    );
    fake.stdout_of(&["packets", "stop", "1"]);
    fake.wait_for_runs_to_end();
}

#[test]
fn rounds_count_only_changed_work_name_each_rung_of_the_ladder_block_at_five_and_stop_the_request()
{
    // The check leaves a new line in a file each time it runs: what a check
    // writes is not the work, so it must not make a round look new.
    let leaves_a_trace = VALIDATION.replace(
        "run: grep -q hello out.txt",
        "run: date +%s%N >> check.log; grep -q hello out.txt",
    );
    let fake = ready(&leaves_a_trace);
    commit_base(&fake);
    let out = fake.project_file("out.txt");
    let mut rounds = Vec::new();
    for attempt in 1..=5 {
        fs::write(&out, format!("attempt {attempt}\n")).expect("work");
        for _ in 0..1 + usize::from(attempt == 1) {
            rounds.push(check(&fake, "o1", &["run"]).1);
        }
        if attempt == 2 {
            // The packet's next agent takes the step-up.
            fake.super_code(&["run", "--purpose", "ask-claude", "Try harder."])
                .env(
                    "SUPER_CODE_PACKET",
                    fake.project_file(".super-code/jobs/1/o1"),
                )
                .assert()
                .success();
        }
    }
    assert!(
        rounds[0].contains("· round 1\n")
            && rounds[0].contains(
                "M1 failed 1 round: take rung 1 of the ladder, `## Choose` step 7 of the policy.\n"
            ),
        "round 1 names rung 1: {}",
        rounds[0]
    );
    assert!(
        rounds[1].contains("Not counted: the work has not changed since round 1.\n"),
        "unchanged work: {}",
        rounds[1]
    );
    for (rung, said) in rounds.iter().enumerate().take(5).skip(2) {
        let rung_said = format!(
            "M1 failed {rung} rounds in a row: take rung {rung} of the ladder, `## Choose` step 7 \
             of the policy.\n"
        );
        assert!(
            said.contains(&rung_said),
            "round {rung} names rung {rung}: {said}"
        );
    }
    assert!(
        rounds[5].contains("M1 is blocked. The request stops.") && !rounds[5].contains("rung 5"),
        "round 5 blocks: {}",
        rounds[5]
    );
    // Each rung above the first is a step-up row (round, must, rung, the run that
    // took it), and each check names the run whose work it judged.
    let store = rusqlite::Connection::open(fake.path("store/runs.db")).expect("store");
    let step_up: Vec<String> = store
        .prepare("SELECT concat_ws(' ', round, check_id, rung, taken_by) FROM step_up ORDER BY id")
        .and_then(|mut rows| rows.query_map([], |row| row.get(0))?.collect())
        .expect("the step-ups");
    let judged: Vec<Option<i64>> = store
        .prepare("SELECT after_run FROM check_record WHERE check_id = 'M1' ORDER BY id")
        .and_then(|mut rows| rows.query_map([], |row| row.get(0))?.collect())
        .expect("the checks");
    assert_eq!(
        (step_up.join(", "), judged),
        (
            "2 M1 2 1, 3 M1 3, 4 M1 4".to_owned(),
            vec![None, None, None, Some(1), Some(1), Some(1), Some(1)]
        ),
        "rungs 2 to 4, the first taken by run 1, and the checks after it judge run 1"
    );
    let shown = fake.stdout_of(&["packets", "show", "1"]);
    assert!(
        shown.contains(
            "o1 status=blocked\n   M1 blocked (cli, work): blocked by super-code: failed 5 rounds in a row\n"
        ) && shown.contains("o2 status=stopped\n"),
        "the block stops the request:\n{shown}"
    );
    let waited = fake.stdout_of(&["packets", "wait", "1"]);
    assert!(
        waited.contains(
            "Request 1 stopped: o1 \"Hello file\" cannot meet M1 `out.txt` holds the word hello.\n\
             Reason: failed 5 rounds in a row   (by super-code: failed 5 rounds in a row)\nStopped: o2 \"Notes\"."
        ),
        "wait names the block:\n{waited}"
    );

    // A run for a stopped packet is refused.
    let stopped = fake
        .super_code(&["run", "--purpose", "ask-claude", "x"])
        .env(
            "SUPER_CODE_PACKET",
            fake.project_file(".super-code/jobs/1/o2"),
        )
        .output()
        .expect("run");
    assert!(
        stopped.status.code() == Some(1)
            && stderr_of(&stopped)
                .contains("packet o2 of job 1 is stopped; it starts nothing more"),
        "a run for a stopped packet: {}",
        stderr_of(&stopped)
    );

    // With `on_block: packet`, a block stops only its own packet.
    let fake = ready(VALIDATION);
    edit_table(&fake, &[("on_block: request", "on_block: packet")]);
    fake.stdout_of(&["packets", "ready", "1"]);
    check(&fake, "o1", &["block", "M1", "--reason", "grep is gone"]);
    let shown = fake.stdout_of(&["packets", "show", "1"]);
    assert!(
        shown.contains("o1 status=blocked\n") && !shown.contains("o2 status=stopped"),
        "the other packet goes on:\n{shown}"
    );
    let (code, text) = check(&fake, "o2", &["run"]);
    assert_eq!(code, Some(0), "the other packet still checks: {text}");
}
