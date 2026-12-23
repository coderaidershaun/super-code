//! Provides a watch trial over a real job, to support the live monitor so that
//! summaries, checks and run ancestry match the CLI's stored records.

use crate::support::{
    Fake, assert_has,
    job::{VALIDATION, act, merged},
};
use super_code::commands::watch::{Node, data::WatchData};
use super_code::store::{Store, place};

#[test]
fn recent_history_never_hides_a_live_worker_or_its_finished_parent() {
    busy_project(None);
    if let Some(server) = crate::support::database::server() {
        busy_project(Some(server));
    }
}

fn busy_project(server: Option<&crate::support::database::Server>) {
    let url = server.map(|db| db.new_database("busy_monitor"));
    crate::support::database::record_new_fakes_in(url.as_deref());
    let fake = Fake::replaying("codex", "codex_tool.jsonl");
    crate::support::database::record_new_fakes_in(None);
    let args = ["run", "--purpose", "ask-codex", "task"];
    fake.super_code(&args)
        .env("SUPER_CODE_JOB", "7")
        .assert()
        .success();
    fake.set("hold", "");
    let mut worker = fake.spawn_with(&args, &[("SUPER_CODE_JOB", "7"), ("SUPER_CODE_RUN", "1")]);
    crate::support::wait_until("second session", || {
        crate::support::events(&fake.stdout_of(&["sessions", "7"])).len() == 2
    });
    if let Some(db) = server {
        db.client("busy_monitor").batch_execute(
            "INSERT INTO run (project,id,purpose,config,config_file,skills,vendor,model,effort,prompt,
                              cwd,command,job,recorder_pid,status)
             SELECT project,n,purpose,config,config_file,skills,vendor,model,effort,prompt,
                    cwd,command,job,recorder_pid,status FROM run,generate_series(3,2003) n WHERE run.id=1"
        ).unwrap();
    } else {
        fake.query::<i64>(
            "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<2001)
         INSERT INTO run (purpose,config,config_file,skills,vendor,model,effort,prompt,cwd,command,
                          job,recorder_pid,started_at,status)
         SELECT purpose,config,config_file,skills,vendor,model,effort,prompt,cwd,command,
                job,recorder_pid,started_at,status FROM run,n WHERE run.id=1 RETURNING id",
        );
    }
    let place = place::locate(
        &fake.project_file(".super-code"),
        None,
        Some(&fake.path("store")),
    )
    .unwrap();
    let store = Store::open(place).unwrap();
    let data = WatchData::load(&store).unwrap();
    let directory = crate::support::events(&fake.stdout_of(&["sessions", "7"]));
    fake.release();
    assert!(worker.wait().unwrap().success());
    assert_eq!(directory.len(), 2003);
    assert_eq!(directory[1]["status"], "running");
    assert_eq!(data.running_count(), 1);
    assert_eq!(data.run(1).unwrap().status, "completed");
    assert_eq!(data.run(2).unwrap().parent, Some(1));
    assert_eq!(store.newest_runs_in_brief(1).unwrap().len(), 1);
    assert!(data.runs.iter().all(|run| run.prompt.is_empty()));
}

#[test]
fn watch_connects_the_job_packets_workers_and_halt() {
    let fake = merged(VALIDATION, &[]);
    fake.write_job("prompt.md", "\nSay hello.\nAnd more.\n");
    let review = r#"super-code clean plan "prune only; freehand"
    super-code run --tier small --role reader --why "find what to prune" "Look for dead code." > /dev/null
    super-code clean outcome prune nothing
    super-code clean outcome smells not-done --reason "left as it is""#;
    act(&fake, review, "true");
    fake.packets("verify");
    fake.refused(&["halt", "raise", "test-halt", "raised for the view"], 3);
    let folder = fake.project_file(".super-code");
    let place = place::locate(&folder, None, Some(&fake.path("store"))).unwrap();
    let data = WatchData::load(&Store::open(place).unwrap()).unwrap();
    let job = data.job("1").unwrap();
    assert_eq!(job.status.as_deref(), Some("awaiting_delivery"));
    assert_eq!(job.request.as_deref(), Some("Say hello."));
    assert_eq!(
        job.said.as_deref(),
        Some("no approval asked (confirm: none)")
    );
    assert_eq!(job.plan.as_deref(), Some("prune only; freehand"));
    assert_eq!(job.outcomes, ["prune nothing", "smells not-done"]);
    assert_eq!(job.packets.len(), 2);
    let packets = [("o1", "Hello file", 1), ("o2", "Notes", 2)];
    for (packet, (id, label, run)) in job.packets.iter().zip(packets) {
        assert_eq!(packet.id, id);
        assert_eq!(packet.label, label);
        assert_eq!(packet.run, Some(run));
        assert_eq!(data.packet_of_run(run), Some(packet));
        assert_eq!(packet.status, "done_with_shortfalls");
        assert_eq!(packet.musts, Some((1, 1)));
        assert_eq!(packet.checks, ["M1 must pass", "N1 negotiable fail"]);
    }
    assert_eq!(data.running_count(), 0);
    let runs = [
        (4, "tier-small"),
        (3, "code-clean-orchestration"),
        (2, "code-orchestration"),
        (1, "code-orchestration"),
    ];
    assert_eq!(data.runs.len(), runs.len());
    for (run, (id, purpose)) in data.runs.iter().zip(runs) {
        assert_eq!((run.run, run.purpose.as_str()), (id, purpose));
        assert_eq!(run.job.as_deref(), Some("1"));
        assert_eq!(run.parent, (id == 4).then_some(3));
    }
    let decisions = |node| {
        data.facts(&node)
            .into_iter()
            .skip_while(|(label, _)| *label != "Decisions")
            .skip(1)
            .map(|(key, value)| format!("{key}: {value}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let hash = &job.policy_hash.as_ref().unwrap()[..8];
    let job_choices = format!(
        "policy: {hash}
pattern: o1 not recorded; step-ups none
pattern: o2 not recorded; step-ups none"
    );
    let agent_choices = format!(
        "tier: tier small claude/haiku/low
chosen: from config default
skills: none, from the config
role: reader
it said why: find what to prune
policy: {hash}"
    );
    assert_eq!(decisions(Node::Job("1".into())), job_choices);
    assert_eq!(decisions(Node::Run(4)), agent_choices);
    assert_eq!(data.halts, ["test-halt: raised for the view"]);
    assert!(data.store.ends_with("/store/runs.db (work)"));
    assert_has(
        &fake.stdout_of(&["watch", "--once"]),
        &["HALT ", "test-halt", "raised for the view"],
    );
}

#[test]
fn a_demo_in_a_pipe_bypasses_both_the_store_and_the_vendor() {
    let fake = Fake::without_vendor();
    fake.write(".super-code/database.yaml", "malformed: [");
    let once = fake.stdout_of(&["watch", "--demo", "--once"]);
    assert_eq!(once, fake.stdout_of(&["watch", "--demo"]));
    assert_has(&once, &["offline demo", "1  Brief", "8  Deliver"]);
    assert!(!once.contains('\u{1b}'));
    assert!(!fake.path("store").exists());
    assert!(!fake.project_file(".super-code/jobs").exists());
}
