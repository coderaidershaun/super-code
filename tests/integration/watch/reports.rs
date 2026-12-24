//! Provides live report and retry trials, to support supervision so that
//! an agent's latest words and its actual outcome survive a continuation.

use std::time::Duration;

use serde_json::json;
use super_code::store::NewRun;
use super_code::vendors::{
    Interruption,
    event::{Outcome, Status},
};

use super::{Fake, Node, Store, WatchData, assert_has, lifecycle::lead_run, monitor};
use crate::support::{database, job::commit_base};

fn project(url: Option<&str>) -> Fake {
    database::record_new_fakes_in(url);
    let fake = Fake::without_vendor();
    database::record_new_fakes_in(None);
    commit_base(&fake);
    fake.stdout_of(&["master", "start", "Release"]);
    fake.stdout_of(&["master", "add", "1", "Design CLI", "Build CLI"]);
    fake
}

fn end(store: &Store, run: i64, status: Status, cost_usd: Option<f64>) {
    let interrupted = status != Status::Completed;
    let outcome = Outcome {
        interruption: interrupted.then_some(Interruption::Access),
        cost_usd,
        ..Outcome::default()
    };
    store
        .finish_run(
            run,
            status,
            Some(i32::from(interrupted)),
            Duration::ZERO,
            &outcome,
        )
        .unwrap();
}

#[test]
fn resumed_agents_show_current_reports_without_tool_arguments_or_private_data() {
    for server in std::iter::once(None).chain(database::server().map(Some)) {
        let url = server.map(|db| db.new_database("watch_reports"));
        let fake = project(url.as_deref());
        let store = monitor(&fake);
        let work = fake.work();
        let lead = lead_run(work.to_str().unwrap());
        let original = store.start_run(&lead).unwrap();
        store
            .add_event(original, r#"{"type":"text","text":"Stale message"}"#)
            .unwrap();
        end(&store, original, Status::Killed, None);
        let current = store
            .start_run(&NewRun {
                resumed_from: Some(original),
                prompt: "private prompt",
                ..lead
            })
            .unwrap();
        let rewrite = store
            .start_run(&NewRun {
                step: Some("fit-job"),
                purpose: "prompt-improve",
                parent: Some(current),
                ..lead_run(fake.work().to_str().unwrap())
            })
            .unwrap();
        store
            .add_event(rewrite, r#"{"type":"text","text":"private rewrite"}"#)
            .unwrap();
        if let Some(server) = server {
            server.client("watch_reports").batch_execute(
                r#"INSERT INTO project (id,repo,host) VALUES ('other','other','other');
                   INSERT INTO run (project,id,purpose,config,config_file,skills,vendor,model,effort,prompt,cwd,command,recorder_pid,status,started_at)
                   SELECT 'other',id,purpose,config,config_file,skills,vendor,model,effort,prompt,cwd,command,recorder_pid,status,started_at
                   FROM run WHERE id=2;
                   INSERT INTO event(project,run_id,seq,body) VALUES
                   ('other',2,100,'{"type":"text","text":"private project"}')"#
            ).unwrap();
        } else {
            store.add_event(current, "not JSON").unwrap();
        }
        let send = |value: serde_json::Value| store.add_event(current, &value.to_string()).unwrap();
        send(json!({"type":"started","command":["private command"]}));
        send(json!({"type":"text","text":"Outside event window"}));
        for _ in 0..64 {
            send(json!({"type":"tool_result","id":"old","output":"private output"}));
        }
        send(json!({"type":"text","text":"Earlier report"}));
        send(json!({"type":"text","text":"\u{1b}]52;c;private payload\u{7}"}));
        send(json!({"type":"text","text":"API_KEY=private-key"}));
        send(json!({"type":"text","text":"Checked\n\tUnicode 界."}));
        send(
            json!({"type":"tool_call","id":"a","name":"Read","input":{"command":"private shell"}}),
        );
        let once = || fake.stdout_of(&["watch", "--once"]);
        let public = |text: &str| {
            for hidden in [
                "private ",
                "private-key",
                "Stale message",
                "Outside event window",
                "\u{1b}",
                "\u{7}",
            ] {
                assert!(!text.contains(hidden), "{text}");
            }
        };
        let plain = once();
        public(&plain);
        assert_has(
            &plain,
            &[
                "agent=1",
                "run=2",
                "activity=tool_call",
                "tool=Read",
                "report=\"Checked Unicode 界.\"",
                "report_at=",
            ],
        );
        assert_eq!(plain.lines().count(), 2);
        let data = WatchData::load(&store).unwrap();
        for id in [original, current] {
            let node = Node::Run(id);
            let row = data.row_text(&node).unwrap();
            assert_has(&row.detail, &["agent 1 · run 2", "Read"]);
            let facts = format!("{:?}", data.facts(&node));
            assert_has(&facts, &["Checked Unicode 界.", "Earlier report", "Read"]);
            public(&facts);
        }
        send(json!({"type":"tool_result","id":"a","output":"private output","is_error":false}));
        let plain = once();
        public(&plain);
        assert_has(
            &plain,
            &["activity=tool_result", "tool=Read", "Checked Unicode 界."],
        );
        send(json!({"type":"error","message":"private diagnostic"}));
        public(&once());
        send(json!({"type":"tool_call","id":"b","name":"private command","input":{}}));
        public(&once());
        send(json!({"type":"text","text":"\u{0}private data"}));
        public(&once());
        send(json!({"type":"text","text":"Done ".to_owned()+&"界".repeat(30_000)}));
        let plain = once();
        assert!(plain.len() < 3000 && plain.contains("Done 界") && plain.contains('…'));
        end(&store, rewrite, Status::Completed, None);
        end(&store, current, Status::Completed, None);
        assert!(!once().contains("report="));
    }
}

#[test]
fn only_an_outstanding_interruption_is_paused_after_a_new_planning_attempt() {
    for url in std::iter::once(None)
        .chain(database::server().map(|db| Some(db.new_database("watch_retries"))))
    {
        let fake = project(url.as_deref());
        let store = monitor(&fake);
        let work = fake.work();
        let root = work.to_str().unwrap();
        let lead = |resumed_from| {
            store
                .start_run(&NewRun {
                    resumed_from,
                    ..lead_run(root)
                })
                .unwrap()
        };
        let decision = |parent| {
            store
                .start_run(&NewRun {
                    purpose: "system-1",
                    step: Some("count-orchestrators"),
                    parent: Some(parent),
                    ..lead_run(root)
                })
                .unwrap()
        };
        let first = lead(None);
        let failed = decision(first);
        end(&store, failed, Status::Failed, Some(0.0));
        end(&store, first, Status::Killed, None);
        let read = || WatchData::load(&store).unwrap();
        assert_eq!(read().row_text(&Node::Run(first)).unwrap().state, "paused");
        let resumed = lead(Some(first));
        let replacement = decision(resumed);
        end(&store, replacement, Status::Completed, None);
        end(&store, resumed, Status::Completed, None);
        let data = read();
        assert_eq!(data.row_text(&Node::Run(first)).unwrap().state, "completed");
        let previous = Node::Run(failed);
        let attempt = data.row_text(&previous).unwrap();
        assert_eq!(attempt.state, "failed");
        assert_has(&attempt.detail, &["access", "retried", "run 4"]);
        let facts = format!("{:?}", data.facts(&previous));
        assert_has(&facts, &["access", "exit 1", "run 4", "completed"]);
        assert_eq!(attempt.spend, "$0");
        for node in [Node::Job("1".into()), Node::Master(1)] {
            assert_eq!(data.row_text(&node).unwrap().spend, "unknown");
            assert!(
                data.facts(&node)
                    .contains(&("spend", "unknown · 1/4 runs reported cost".into()))
            );
        }
        let more = lead(Some(resumed));
        end(&store, more, Status::Completed, Some(1.0));
        assert!(
            read()
                .facts(&Node::Master(1))
                .contains(&("spend", "≥$1.00 · 2/5 runs reported cost".into()))
        );
    }
}
