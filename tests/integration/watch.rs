//! Provides the test of what the live `super-code watch` reads — a job with its packets,
//! checks, clean-up and agents, and an open halt — to support a screen that only a
//! terminal draws so that the loader behind it is run over a store the commands wrote.

use std::fs;

use super_code::commands::watch::Node;
use super_code::commands::watch::data::WatchData;
use super_code::store::{Store, place};

use crate::support::job::{VALIDATION, act, merged};

#[test]
fn the_live_view_loads_a_job_with_its_packets_checks_clean_up_agents_and_halt() {
    let fake = merged(VALIDATION, &[]);
    fs::write(
        fake.project_file(".super-code/jobs/1/prompt.md"),
        "Say hello.\nAnd more.\n",
    )
    .expect("the request");
    let orchestrator = r#"    super-code clean plan "prune only; freehand"
    super-code run --tier small --role reader --why "find what to prune" "Look for dead code." > /dev/null
    super-code clean outcome prune nothing
    super-code clean outcome smells not-done --reason "left as it is""#;
    act(&fake, orchestrator, "    true");
    fake.stdout_of(&["packets", "verify", "1"]);
    fake.super_code(&["halt", "raise", "test-halt", "raised for the view"])
        .assert()
        .code(3);

    let place = place::locate(
        &fake.project_file(".super-code"),
        None,
        Some(&fake.path("store")),
    )
    .expect("the place of the store");
    let data = WatchData::load(&Store::open(place).expect("the store")).expect("the view's data");

    let job = data.job("1").expect("the job");
    assert_eq!(
        (
            job.status.as_deref(),
            job.request.as_deref(),
            job.said.as_deref(),
            job.plan.as_deref(),
            job.outcomes.join(", ").as_str(),
        ),
        (
            Some("awaiting_delivery"),
            Some("Say hello."),
            Some("no approval asked (confirm: none)"),
            Some("prune only; freehand"),
            "prune nothing, smells not-done",
        ),
        "the job, its request's first line and its clean-up"
    );
    let packets: Vec<_> = job
        .packets
        .iter()
        .map(|packet| {
            (
                packet.id.as_str(),
                packet.label.as_str(),
                packet.status.as_str(),
                packet.run,
                packet.musts,
                packet.checks.join(", "),
            )
        })
        .collect();
    let checks = || "M1 must pass, N1 negotiable fail".to_owned();
    assert_eq!(
        packets,
        [
            (
                "o1",
                "Hello file",
                "done_with_shortfalls",
                Some(1),
                Some((1, 1)),
                checks()
            ),
            (
                "o2",
                "Notes",
                "done_with_shortfalls",
                Some(2),
                Some((1, 1)),
                checks()
            ),
        ],
        "each packet with its orchestrator's run and the latest result of each check"
    );
    let runs: Vec<_> = data
        .runs
        .iter()
        .map(|run| {
            (
                run.run,
                run.purpose.as_str(),
                run.parent,
                run.job.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        runs,
        [
            (4, "tier-small", Some(3), Some("1")),
            (3, "code-clean-orchestration", None, Some("1")),
            (2, "code-orchestration", None, Some("1")),
            (1, "code-orchestration", None, Some("1")),
        ],
        "the runs newest first, each under the run that started it"
    );
    assert_eq!(
        (
            data.packet_of_run(2).map(|packet| packet.id.as_str()),
            data.running_count()
        ),
        (Some("o2"), 0)
    );
    // The panel's facts of each choice, under their own line.
    let decisions = |node: Node| {
        let facts = data.facts(&node);
        let from = facts
            .iter()
            .position(|(label, _)| *label == "Decisions")
            .expect("a Decisions line");
        facts[from + 1..]
            .iter()
            .map(|(label, value)| format!("{label}: {value}"))
            .collect::<Vec<_>>()
    };
    let hash = job
        .policy_hash
        .as_deref()
        .expect("the policy the job started under");
    let policy = format!("policy: {}", &hash[..8]);
    assert_eq!(
        decisions(Node::Job("1".to_owned())),
        [
            policy.clone(),
            "pattern: o1 not recorded; step-ups none".to_owned(),
            "pattern: o2 not recorded; step-ups none".to_owned(),
        ],
        "the job's"
    );
    assert_eq!(
        decisions(Node::Run(4)),
        [
            "tier: tier small claude/haiku/low".to_owned(),
            "chosen: from config default".to_owned(),
            "skills: none, from the config".to_owned(),
            "role: reader".to_owned(),
            "it said why: find what to prune".to_owned(),
            policy,
        ],
        "an agent's"
    );
    assert_eq!(data.halts, ["test-halt: raised for the view"]);
    assert!(
        data.store.ends_with("/store/runs.db (work)"),
        "the records and the repository the view names: {}",
        data.store
    );
}

#[test]
fn a_demo_in_a_pipe_bypasses_both_the_store_and_the_vendor() {
    let fake = crate::support::Fake::without_vendor();
    // No real vendor is on PATH. Even an unreadable store must be irrelevant.
    fs::write(
        fake.project_file(".super-code/database.yaml"),
        "malformed: [",
    )
    .unwrap();
    let once = fake.stdout_of(&["watch", "--demo", "--once"]);
    assert_eq!(once, fake.stdout_of(&["watch", "--demo"]));
    assert!(
        once.contains("offline demo") && once.contains("1  Brief") && once.contains("8  Deliver")
    );
    assert!(!once.contains('\u{1b}'));
    assert!(!fake.path("store").exists());
    assert!(!fake.project_file(".super-code/jobs").exists());
}
