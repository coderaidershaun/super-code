//! Provides a watch trial over a real job, to support the live monitor so that
//! summaries, checks and run ancestry match the CLI's stored records.

use crate::support::{
    Fake, assert_has,
    job::{VALIDATION, act, merged},
};
use super_code::commands::watch::{Node, data::WatchData};
use super_code::store::{JobField, Store, place};

fn monitor(fake: &Fake) -> Store {
    let folder = fake.project_file(".super-code");
    let place = place::locate(&folder, None, Some(&fake.path("store"))).unwrap();
    Store::open(place).unwrap()
}

#[test]
fn a_master_shows_its_jobs_and_unread_mail_while_a_stop_drains() {
    use std::time::Duration;
    use super_code::store::{Mailbox, NewCleanStep, NewMessage, PacketField};
    use super_code::vendors::event::{Outcome, Status};

    let fake = Fake::without_vendor();
    crate::support::job::commit_base(&fake);
    fake.stdout_of(&["master", "start", "Build a release"]);
    for label in ["Design CLI", "Write docs"] {
        fake.stdout_of(&["master", "add", "1", label, "Work independently"]);
    }
    let store = monitor(&fake);
    let root = fake.work().display().to_string();
    let master = 1;
    let first = Node::Job("1".into());
    let second = Node::Job("2".into());
    let group = Node::Master(master);
    let load = || WatchData::load(&store).unwrap();
    let assigned = load();
    assert_eq!(assigned.children(None), std::slice::from_ref(&group));
    assert_eq!(
        assigned.children(Some(&group)),
        [first.clone(), second.clone()]
    );
    assert_eq!(assigned.row_text(&first).unwrap().state, "assigned");
    assert!(!assigned.is_live(&group));

    // Keep the recorder in this process so the stop cannot race the observation.
    let launch = |resumed_from| {
        store
            .start_run(&super_code::store::NewRun {
                purpose: "code-lead",
                label: Some("Design CLI"),
                config: "default",
                config_file: "config-default.yaml",
                overridden: None,
                skills: &[],
                skills_version: None,
                vendor: "codex",
                model: "test",
                effort: "high",
                inexact: None,
                prompt: "Plan",
                cwd: &root,
                command: &[],
                session: None,
                resumed_from,
                parent: None,
                step: Some("plan"),
                skills_from: "config",
                role: None,
                why: None,
                job: Some("1"),
                packet: None,
            })
            .unwrap()
    };
    let lead = launch(None);
    let mail = Mailbox::Lead("1");
    let id = store
        .queue_message(&NewMessage {
            recipient: mail,
            sender: Some(lead),
            in_reply_to: None,
            peer: false,
            body: "Private question",
        })
        .unwrap()
        .unwrap();
    let active = load();
    assert!(active.is_live(&group));
    assert_eq!(
        active.trail(&Node::Run(lead)),
        [group.clone(), first.clone(), Node::Run(lead)]
    );
    assert_eq!(active.kind(&Node::Run(lead)).name(), "code-lead");
    assert!(
        active
            .facts(&first)
            .iter()
            .any(|(_, line)| line.contains(&format!("super-code message {lead} ")))
    );
    assert_eq!(active.row_text(&first).unwrap().state, "planning");
    assert!(
        active
            .row_text(&first)
            .unwrap()
            .detail
            .contains("Design CLI")
    );
    assert!(
        active
            .facts(&group)
            .iter()
            .any(|(_, line)| line.contains("1 unread"))
    );
    let once = || fake.stdout_of(&["watch", "--once"]);
    let live = once();
    assert_has(
        &live,
        &[
            "status=running",
            "job_status=planning",
            "master=1",
            "assignment=\"Design CLI\"",
            "lead_unread=1",
        ],
    );
    assert!(!live.contains("Private question"));
    assert_eq!(store.lead_unread("1").unwrap(), 1);
    store.set_job("2", JobField::Status, &"finished").unwrap();
    let snapshot = || store.master(master).unwrap().unwrap();
    store.set_master_stop(&snapshot(), true).unwrap();
    let stopping = load();
    assert_eq!(stopping.row_text(&first).unwrap().state, "stopping");
    assert_eq!(stopping.row_text(&second).unwrap().state, "finished");
    assert_eq!(stopping.row_text(&group).unwrap().state, "stopping");
    assert!(once().contains("job=1 status=stopping"));
    let folder = std::fs::File::open(fake.job_file("")).unwrap();
    folder.try_lock().unwrap();
    let outcome = Outcome::default();
    let done = |id| store.finish_run(id, Status::Completed, Some(0), Duration::ZERO, &outcome);
    done(lead).unwrap();
    let draining = load();
    assert_eq!(draining.running_count(), 0);
    assert_eq!(draining.row_text(&group).unwrap().state, "stopping");
    assert!(once().contains("job=1 status=stopping"));
    drop(folder);
    let stopped = load();
    assert_eq!(stopped.row_text(&group).unwrap().state, "stopped");
    assert!(!stopped.is_live(&group));
    assert!(
        stopped
            .facts(&group)
            .iter()
            .any(|(_, line)| line.contains("super-code master resume 1"))
    );
    let plain = once();
    assert_has(&plain, &["job=1 status=stopped", "lead_unread=1"]);
    assert!(!plain.contains("job=2") && !plain.contains("status=running"));
    store.mark_read(mail, id).unwrap();
    store.set_master_stop(&snapshot(), false).unwrap();
    let events = crate::support::events(&fake.stdout_of(&["show", "1", "--events"]));
    let result = crate::support::only(&events, "result");
    assert_eq!(result["interruption"], "stopped");
    assert_eq!(result["status"], "killed");
    assert_eq!(fake.record("1")["interruption"], "stopped");
    assert_eq!(load().row_text(&first).unwrap().state, "paused");
    let planned = launch(Some(lead));
    done(planned).unwrap();
    fake.write_job("brief.md", "Release the CLI.");
    fake.write_job("orchestrators.txt", "label=Design\n");
    fake.packets("new");
    assert_eq!(load().row_text(&first).unwrap().state, "failed");
    fake.write_job("o1/fitted.md", "Release the CLI.");
    assert_eq!(load().row_text(&first).unwrap().state, "review");
    assert!(!once().contains("lead_unread=1"));

    // The same lead supervises the work after planning. Its live session
    // must not leave a completed set of packets looking like an active build.
    let resumed = launch(Some(planned));
    store.set_job("1", JobField::Status, &"running").unwrap();
    store
        .set_packet("1", "o1", PacketField::Status, &"done")
        .unwrap();
    let built = load();
    assert_eq!(built.row_text(&first).unwrap().state, "built");
    assert!(built.is_live(&first));
    assert_has(&once(), &["purpose=code-lead", "job_status=ended"]);
    store.set_job("1", JobField::Status, &"merged").unwrap();
    assert_eq!(load().row_text(&first).unwrap().state, "combined");
    assert!(once().contains("job_status=merged"));
    store
        .finish_run(
            resumed,
            Status::Failed,
            Some(1),
            Duration::ZERO,
            &Outcome {
                interruption: Some(super_code::vendors::Interruption::Context),
                ..Outcome::default()
            },
        )
        .unwrap();
    assert_eq!(load().row_text(&first).unwrap().state, "paused");
    assert_has(&once(), &["job=1 status=paused", "interruption=context"]);

    store.set_job("2", JobField::ApplyMode, &"commit").unwrap();
    store
        .set_clean_step(&NewCleanStep {
            job: "2",
            step: "apply",
            position: 1,
            status: "not_applied",
            purpose: None,
            runs: &[],
            detail: "The base branch changed",
            added: None,
            removed: None,
        })
        .unwrap();
    let pending = load();
    assert_eq!(pending.row_text(&second).unwrap().state, "unapplied");
    assert!(
        pending
            .facts(&second)
            .iter()
            .any(|(_, line)| line == "super-code clean 2")
    );
    assert!(once().contains("job=2 status=not_applied"));
}

#[test]
fn an_empty_master_and_a_second_delivery_are_visible_through_a_hold() {
    let fake = Fake::without_vendor();
    crate::support::job::commit_base(&fake);
    fake.stdout_of(&["master", "start", "Private request"]);
    let store = monitor(&fake);
    let load = || WatchData::load(&store).unwrap();
    let once = || fake.stdout_of(&["watch", "--once"]);
    let group = Node::Master(1);
    let first = Node::Job("1".into());
    let empty = load();
    assert!(empty.contains(&group));
    assert_eq!(empty.children(None), std::slice::from_ref(&group));
    assert_eq!(empty.row_text(&group).unwrap().state, "planning");
    assert_eq!(once().trim(), "master=1 status=planning");
    let hold = |stop| {
        let snapshot = store.master(1).unwrap().unwrap();
        store.set_master_stop(&snapshot, stop).unwrap();
    };
    hold(true);
    assert_eq!(load().row_text(&group).unwrap().state, "stopped");
    assert_eq!(once().trim(), "master=1 status=stopped");
    hold(false);
    fake.stdout_of(&["master", "add", "1", "Library", "Build the library"]);
    fake.write_job("prompt.md", &"x".repeat(100_000));
    store.set_job("1", JobField::Status, &"finished").unwrap();
    let done = load();
    let preview = done.job("1").unwrap().request.as_ref().unwrap();
    assert!(preview.ends_with('…') && preview.len() < 5_000);
    assert_eq!(done.row_text(&group).unwrap().state, "jobs done");
    assert!(done.facts(&group).iter().any(|(key, _)| *key == "review"));
    let folder = std::fs::File::open(fake.job_file("")).unwrap();
    folder.try_lock().unwrap();
    let busy = load();
    assert_eq!(busy.row_text(&first).unwrap().state, "busy");
    assert_eq!(busy.row_text(&group).unwrap().state, "running");
    assert!(once().contains("job=1 status=busy"));
    hold(true);
    let draining = load();
    assert_eq!(draining.row_text(&group).unwrap().state, "stopping");
    let facts = draining.facts(&group);
    assert!(facts.iter().all(|(key, _)| *key != "resume"));
    assert!(once().contains("job=1 status=stopping"));
    drop(folder);
    assert_eq!(load().row_text(&group).unwrap().state, "stopped");
    assert!(once().is_empty());
}

#[test]
fn watch_projects_a_lost_connection_before_any_waiter_rewrites_the_packet() {
    let fake = crate::support::job::ready(VALIDATION);
    crate::support::job::commit_base(&fake);
    fake.set(
        "stdout",
        r#"{"type":"result","is_error":true,"errors":["Network is unreachable"]}
"#,
    );
    fake.set("hold-o2", "");
    fake.set(
        "act",
        r#"if [ "${SUPER_CODE_PACKET##*/}" = o2 ]; then
        while [ -f "$FAKE_STATE/hold-o2" ]; do sleep 0.1; done
    fi"#,
    );
    fake.packets("start");
    crate::support::wait_until("first packet disconnected", || {
        fake.record("1")["status"] != "running"
    });
    let store = monitor(&fake);
    let active = WatchData::load(&store).unwrap();
    let mixed = fake.stdout_of(&["watch", "--once"]);
    std::fs::remove_file(fake.path("state/hold-o2")).unwrap();
    fake.wait_for_runs_to_end();
    assert_eq!(active.running_count(), 1);
    assert_eq!(active.job("1").unwrap().packets[0].status, "paused");
    assert_has(
        &mixed,
        &[
            "job=1 status=running",
            "packets=o1:paused",
            "interruption=network",
        ],
    );
    let data = WatchData::load(&store).unwrap();
    assert_eq!(
        data.row_text(&Node::Job("1".into())).unwrap().state,
        "paused"
    );
    assert!(
        data.job("1")
            .unwrap()
            .packets
            .iter()
            .all(|p| p.status == "paused")
    );
    assert_has(
        &fake.stdout_of(&["watch", "--once"]),
        &["job=1 status=paused", "interruption=network"],
    );
    assert!(
        store
            .packets("1")
            .unwrap()
            .iter()
            .all(|p| p.status == "running")
    );
}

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
    crate::support::job::commit_base(&fake);
    fake.stdout_of(&["master", "start", "Check history"]);
    for name in ["Earlier", "Current"] {
        fake.stdout_of(&["master", "add", "1", name, "Independent work"]);
    }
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
    // The first assignment has no run in the window. It alone has an estimate.
    let columns = "purpose,config,config_file,skills,vendor,model,effort,prompt,cwd,command,recorder_pid,status,started_at";
    let usage = "job,tokens_input,tokens_output,tokens_cache_read,tokens_cache_write,tokens_reasoning,tokens_from,cost_usd";
    let values = "CASE WHEN i=3 THEN '1' WHEN i>=2005 THEN '2' ELSE job END,
        10,2,50,5,1,CASE WHEN i=3 THEN 'turns' ELSE 'end' END,CASE WHEN i<>2006 THEN 0.5 END";
    if let Some(db) = server {
        db.client("busy_monitor").batch_execute(&format!(
            "INSERT INTO run (project,id,{columns},{usage})
             SELECT project,i,{columns},{values} FROM run,generate_series(3,2006) n(i) WHERE run.id=1;
             INSERT INTO project (id,repo,host) VALUES ('other','other','other');
             INSERT INTO master (project,id,creation_key,request,config,root) VALUES ('other',9,'a','a','a','a');
             INSERT INTO run (project,id,{columns},{usage})
             SELECT 'other',id,{columns},{usage} FROM run WHERE id=3"
        )).unwrap();
    } else {
        fake.query::<i64>(&format!(
            "WITH RECURSIVE n(i) AS (VALUES(3) UNION ALL SELECT i+1 FROM n WHERE i<2006)
             INSERT INTO run (id,{columns},{usage})
             SELECT i,{columns},{values} FROM run,n WHERE run.id=1 RETURNING id"
        ));
    }
    let store = monitor(&fake);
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
    assert_eq!(data.runs.len(), 2002);
    assert!(!data.contains(&Node::Master(9)));
    assert!(data.run(3).is_none());
    let old = Node::Job("1".into());
    assert_eq!(data.spent(&old).tokens.unwrap().total(), 67);
    let agents = ("agents", "1 run, 0 at work · 0 shown".to_owned());
    assert!(data.facts(&old).contains(&agents));
    let master = data.row_text(&Node::Master(1)).unwrap();
    assert_eq!(master.tokens, "≈201");
    assert_eq!(master.spend, "≥$1.00");
    assert_eq!(master.hit, "76%");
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
    let data = WatchData::load(&monitor(&fake)).unwrap();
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
