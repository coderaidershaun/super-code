//! Provides interrupted agent scenarios, to support recovery after a dependency returns
//! so that the job, checkout and watch selection survive every continuation.

use crate::support::{Fake, assert_has, database, events, job, only, rejected, stdout, wait_until};
use super_code::commands::watch::{Node, data::WatchData};
use super_code::store::{Store, place};

fn monitor(fake: &Fake) -> WatchData {
    let folder = fake.project_file(".super-code");
    let place = place::locate(&folder, None, Some(&fake.path("store"))).unwrap();
    WatchData::load(&Store::open(place).unwrap()).unwrap()
}

#[test]
fn a_reported_database_outage_survives_a_success_exit_and_resumes_in_place() {
    for database in [None, database::server().map(|s| s.new_database("downtime"))] {
        database::record_new_fakes_in(database.as_deref());
        let fake = Fake::replaying("codex", "codex_tool.jsonl");
        database::record_new_fakes_in(None);
        let job = ("SUPER_CODE_JOB", "7");
        fake.rejects(&["pause", "database"], "active");
        // Publish the provider's ID before requesting a pause. The recorder
        // may stop the whole group as soon as it sees that request.
        fake.set("stdout-1", "");
        fake.set(
            "act",
            r#"
printf 'retained' > partial
cat "$FAKE_STATE/stdout"
super-code pause database > "$FAKE_STATE/pause"
"#,
        );
        let mut start = fake.super_code(&["run", "--purpose", "ask-codex", "work"]);
        start.env(job.0, job.1);
        let output = start.assert().code(1);
        let lines = events(std::str::from_utf8(&output.get_output().stdout).unwrap());
        let result = only(&lines, "result");
        assert_eq!(result["interruption"], "database");
        assert_ne!(result["status"], "completed");
        let stored = fake.record("1");
        assert_eq!(stored["interruption"], "database");
        assert!(stored["session_id"].is_string());
        assert_eq!(fake.calls(), 1);
        let log = || events(&fake.stdout_of(&["downtime", "7"]));
        let first = log();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0]["agent"], 1);
        assert_eq!(first[0]["run"], 1);
        assert_eq!(first[0]["reason"], "database");
        assert_eq!(first[0]["paused_at"], stored["ended_at"]);
        assert!(first[0]["resumed_at"].is_null());
        assert!(fake.stdout_of(&["downtime", "8"]).is_empty());
        let mut other = fake.super_code(&["downtime", "8"]);
        other.env("SUPER_CODE_RUN", "1");
        rejected(other, "own job");
        let mut old = fake.super_code(&["pause", "database"]);
        old.env("SUPER_CODE_RUN", "1");
        rejected(old, "ended");

        fake.set("act", r#"cat partial > "$FAKE_STATE/recovered""#);
        fake.set("hold", "");
        let mut resumed = fake.spawn_super_code(&["run", "--resume", "1", "continue"]);
        wait_until("the resumed vendor reads the original checkout", || {
            fake.path("state/recovered").exists()
        });
        let line = fake.stdout_of(&["watch", "--once"]);
        assert_has(
            &line,
            &["run=2", "agent=1", "resumed_from=1", "downtime_ms="],
        );
        assert_eq!(fake.read_state("recovered"), "retained");
        fake.release();
        assert!(resumed.wait().unwrap().success());
        let second = fake.record("2");
        assert_eq!(second["cwd"], stored["cwd"]);
        assert_eq!(second["session_id"], stored["session_id"]);
        let log = log();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0]["resumed_by"], 2);
        assert_eq!(log[0]["resumed_at"], second["started_at"]);
        assert_eq!(
            log[0]["downtime_ms"].as_i64(),
            Some(
                super_code::store::millis_of(second["started_at"].as_str().unwrap()).unwrap()
                    - super_code::store::millis_of(stored["ended_at"].as_str().unwrap()).unwrap()
            )
        );
        let sessions = events(&fake.stdout_of(&["sessions", "7"]));
        assert_eq!(sessions.len(), 2);
        assert!(sessions.iter().all(|s| s["agent"] == 1));
        fake.rejects(
            &["run", "--resume", "1", "--fresh", "duplicate"],
            "continued",
        );
        assert_eq!(fake.calls(), 2);
    }
}

#[test]
fn watch_groups_all_turns_and_keeps_their_children_and_spend() {
    let fake = Fake::replaying("codex", "codex_tool.jsonl");
    let run = |args: &[&str], parent: Option<&str>| {
        let mut command = fake.super_code(args);
        command.env("SUPER_CODE_JOB", "1");
        if let Some(parent) = parent {
            command.env("SUPER_CODE_RUN", parent);
        }
        stdout(command)
    };
    let work = ["run", "--purpose", "ask-codex", "work"];
    run(&work, None);
    run(&work, Some("1"));
    // The caller of the continuation is a descendant, never a new parent.
    run(&["run", "--resume", "1", "continue"], Some("2"));
    run(&["run", "--resume", "2", "--fresh", "finish"], Some("3"));
    run(&work, Some("3"));
    let data = monitor(&fake);
    let job = Node::Job("1".into());
    let parent = Node::Run(1);
    assert_eq!(data.children(Some(&job)), std::slice::from_ref(&parent));
    assert_eq!(data.children(Some(&parent)), [Node::Run(2), Node::Run(5)]);
    assert_eq!(data.row_text(&parent).unwrap().state, "completed");
    assert_has(
        &data.row_text(&parent).unwrap().detail,
        &["agent 1 · run 3"],
    );
    let spent = data.spent(&job).tokens.unwrap();
    let first = WatchData::own_spent(data.run(1).unwrap()).tokens.unwrap();
    assert!(first.total() > 0);
    assert_eq!(spent.total(), first.total() * 5);
    assert_eq!(data.spent(&parent).tokens.unwrap(), spent);
    assert!(fake.stdout_of(&["downtime", "1"]).is_empty());
}

#[test]
fn paused_work_is_neither_a_pass_nor_an_escalation() {
    let fake = job::project();
    fake.write_job("orchestrators.txt", "label=Greeting\n");
    fake.packets("new");
    fake.write_packet("o1", job::VALIDATION);
    fake.packets("ready");
    job::commit_base(&fake);
    fake.set(
        "stdout-2",
        r#"{"type":"result","session_id":"unfinished-worker","result":"paused"}"#,
    );
    fake.set(
        "act",
        r#"
if [ "$SUPER_CODE_RUN" = 1 ]; then
  super-code run --tier small "work" > "$FAKE_STATE/worker"
  super-code check run > "$FAKE_STATE/check" 2>&1
  super-code check done > "$FAKE_STATE/done" 2>&1
else
  echo hello > out.txt
  super-code pause database
fi"#,
    );
    fake.packets("start");
    let text = fake.stdout_of(&["packets", "wait", "1", "--timeout", "60"]);
    assert_has(&text, &["status=paused", "database"]);
    for name in ["check", "done"] {
        assert_has(&fake.read_state(name), &["database", "paused"]);
    }
    assert_eq!(fake.query::<i64>("SELECT COUNT(*) FROM check_record"), [0]);

    // A replacement owner sees a passing file. That alone must not give it
    // permission to commit everything the paused worker left in the tree.
    fake.set(
        "act",
        r#"
super-code run --resume 2 --fresh --cwd "$FAKE_STATE" finish > "$FAKE_STATE/moved" 2>&1
super-code run --tier small replacement > "$FAKE_STATE/replacement" 2>&1
super-code check fail N1 --reason "no notes" > "$FAKE_STATE/judge" 2>&1
super-code check done > "$FAKE_STATE/done" 2>&1"#,
    );
    for _ in 0..2 {
        fake.packets("start");
        assert_has(&fake.packets("wait"), &["status=paused", "database"]);
        assert_has(&fake.read_state("moved"), &["original checkout"]);
        assert_has(
            &fake.read_state("replacement"),
            &["run 2", "paused", "database"],
        );
        for name in ["judge", "done"] {
            assert_has(&fake.read_state(name), &["run 2", "database", "paused"]);
        }
        assert_eq!(fake.query::<i64>("SELECT COUNT(*) FROM check_record"), [0]);
        assert_has(
            &fake.stdout_of(&["watch", "--once"]),
            &["status=paused", "interruption=database"],
        );
    }
    fake.set(
        "act",
        r#"
if [ "$SUPER_CODE_RUN" = 5 ]; then
  super-code run --resume 2 --summary </dev/null > "$FAKE_STATE/resumed"
  super-code check fail N1 --reason "no notes" > "$FAKE_STATE/judge"
  super-code check done > "$FAKE_STATE/done"
else
  cat out.txt > "$FAKE_STATE/recovered"
fi"#,
    );
    fake.packets("start");
    assert_has(&fake.packets("wait"), &["status=done_with_shortfalls"]);
    assert_eq!(fake.read_state("recovered"), "hello\n");
    assert_eq!(fake.record("6")["resumed_from"], 2);
    assert_eq!(
        events(&fake.stdout_of(&["downtime", "1"]))[0]["resumed_by"],
        6
    );
    assert_eq!(monitor(&fake).children(Some(&Node::Run(1))), [Node::Run(2)]);
}

#[test]
fn resuming_an_interrupted_assignment_and_rejecting_stale_work_need_no_prompt_review() {
    let fake = job::project();
    fake.set(
        "stdout-1",
        r#"{"type":"result","is_error":true,"session_id":"read","result":"Usage limit reached"}"#,
    );
    fake.super_code(&["run", "--tier", "small", "work"])
        .env("SUPER_CODE_JOB", "1")
        .assert()
        .code(1);
    fake.write_config(
        "prompt",
        "default: {base: {checks: {goal: [major, 'Goal?']}}}\nvendors: {}",
    );
    fake.stdout_of(&["run", "--resume", "1"]);
    assert_eq!(fake.calls(), 2);
    let (args, prompt) = fake.call(2);
    assert!(args.windows(2).any(|a| a == ["--resume", "read"]));
    assert_has(
        &prompt,
        &[
            "unfinished assignment",
            "super-code show 1",
            "super-code inbox --peek 1",
        ],
    );
    fake.rejects(&["run", "--resume", "1", "duplicate"], "already continued");
    assert_eq!(fake.calls(), 2);
    fake.stdout_of(&["run", "--resume", "2", "new task"]);
    assert_eq!(fake.record("3")["purpose"], "system-1");
    assert_eq!(fake.record("4")["resumed_from"], 2);
}

#[test]
fn a_provider_killed_by_a_signal_preserves_the_partial_turn() {
    let fake = Fake::replaying("codex", "codex_tool.jsonl");
    fake.set(
        "act",
        r#"echo '{"type":"thread.started","thread_id":"surviving"}'
kill -KILL "$PPID""#,
    );
    fake.super_code(&["run", "--purpose", "ask-codex", "write"])
        .assert()
        .code(1);
    let run = fake.record("1");
    assert_eq!(run["session_id"], "surviving");
    assert_eq!(run["interruption"], "interrupted");
    fake.set("act", "true");
    fake.stdout_of(&["run", "--resume", "1"]);
    assert!(fake.call(2).0.iter().any(|a| a == "surviving"));
}

#[test]
fn a_worker_keeps_its_parent_and_skills_when_resumed_beyond_the_watch_window() {
    use std::time::Duration;
    use super_code::store::NewRun;
    use super_code::vendors::event::{Outcome, Status};

    for server in std::iter::once(None).chain(database::server().map(Some)) {
        let url = server.map(|db| db.new_database("continued_watch"));
        database::record_new_fakes_in(url.as_deref());
        let fake = Fake::without_vendor();
        database::record_new_fakes_in(None);
        let folder = fake.project_file(".super-code");
        let place = place::locate(&folder, None, Some(&fake.path("store"))).unwrap();
        let store = Store::open(place).unwrap();
        let root = fake.work().display().to_string();
        let skills = ["first".into(), "second".into(), "unread".into()];
        let start = |purpose: &str, parent, resumed_from| {
            store
                .start_run(&NewRun {
                    purpose,
                    label: None,
                    config: "default",
                    config_file: "config-default.yaml",
                    overridden: None,
                    skills: &skills,
                    skills_version: None,
                    vendor: "claude",
                    model: "test",
                    effort: "low",
                    inexact: None,
                    prompt: "task",
                    cwd: &root,
                    command: &[],
                    session: None,
                    resumed_from,
                    parent,
                    step: None,
                    skills_from: "config",
                    role: None,
                    why: None,
                    job: Some("1"),
                    packet: None,
                })
                .unwrap()
        };
        let finish = |id| {
            store
                .finish_run(
                    id,
                    Status::Completed,
                    Some(0),
                    Duration::ZERO,
                    &Outcome::default(),
                )
                .unwrap()
        };
        let owner = start("code-orchestration", None, None);
        let worker = start("tier-small", Some(owner), None);
        store
            .note_skills_read(worker, &["first/SKILL.md".into()])
            .unwrap();
        finish(worker);
        finish(owner);
        let next = start("tier-small", None, Some(worker));
        store
            .note_skills_read(next, &["second/SKILL.md".into(), "first/SKILL.md".into()])
            .unwrap();
        finish(next);

        // Evict the whole tree, then resume just the worker from the host.
        let columns = "purpose,config,config_file,skills,vendor,model,effort,prompt,cwd,command,recorder_pid,status,started_at";
        if let Some(db) = server {
            db.client("continued_watch").batch_execute(&format!(
                "INSERT INTO run (project,id,{columns},job)
                 SELECT project,i,{columns},'2' FROM run,generate_series(4,2004) n(i) WHERE run.id=1;
                 UPDATE project SET last_run=2004"
            )).unwrap();
        } else {
            fake.query::<i64>(&format!(
                "WITH RECURSIVE n(i) AS (VALUES(4) UNION ALL SELECT i+1 FROM n WHERE i<2004)
                 INSERT INTO run (id,{columns},job)
                 SELECT i,{columns},'2' FROM run,n WHERE run.id=1 RETURNING id"
            ));
        }
        let current = start("tier-small", None, Some(next));
        assert_eq!(current, 2005);
        store
            .add_event(
                current,
                r#"{"type":"text","text":"Publishing checked changes"}"#,
            )
            .unwrap();
        assert_eq!(store.newest_runs_in_brief(1).unwrap().len(), 1);
        assert!(store.newest_runs_in_brief(0).unwrap().is_empty());
        let agent = Node::Run(worker);
        let check = |state| {
            let data = WatchData::load(&store).unwrap();
            assert!(data.run(4).is_none());
            assert!(data.run(current).unwrap().skills_read.is_empty());
            assert_eq!(
                data.children(Some(&Node::Job("1".into()))),
                [Node::Run(owner)]
            );
            assert_eq!(
                data.children(Some(&Node::Run(owner))),
                std::slice::from_ref(&agent)
            );
            assert_eq!(data.kind(&Node::Run(current)).name(), "worker");
            let row = data.row_text(&agent).unwrap();
            assert_eq!(row.state, state);
            assert_has(&row.detail, &["agent 2 · run 2005"]);
            let facts = data.facts(&agent);
            let report = facts.iter().any(|(key, value)| {
                *key == "report" && value.contains("Publishing checked changes")
            });
            assert_eq!(report, state == "running");
            assert!(facts.contains(&("assigned", "✓first, ✓second, unread".into())));
            assert!(facts.contains(&("files opened", "first/SKILL.md, second/SKILL.md".into())));
        };
        check("running");
        assert_has(
            &fake.stdout_of(&["watch", "--once"]),
            &[
                "run=2005",
                "agent=2",
                "skills=✓first,✓second,unread",
                "report=\"Publishing checked changes\"",
            ],
        );
        finish(current);
        check("completed");
    }
}

#[test]
fn a_pause_blocks_an_immediate_child_even_before_the_next_recorder_poll() {
    let fake = job::project();
    fake.set(
        "act",
        r#"
if [ "$SUPER_CODE_RUN" = 1 ]; then
  super-code pause database
  super-code run --tier small "extra" </dev/null > "$FAKE_STATE/attempt" 2>&1
else
  touch "$FAKE_STATE/unwanted"
fi"#,
    );
    fake.super_code(&["run", "--tier", "standard", "original"])
        .env("SUPER_CODE_JOB", "1")
        .assert()
        .code(1);
    assert_eq!(fake.calls(), 1);
    assert!(!fake.path("state/unwanted").exists());
    assert_eq!(fake.record("1")["interruption"], "database");
    let mut late = fake.super_code(&["run", "--tier", "small", "late"]);
    late.env("SUPER_CODE_JOB", "1").env("SUPER_CODE_RUN", "1");
    rejected(late, "paused");
}
