//! Provides tests of the CLI inbox, to support asynchronous delegation so that
//! a lead knows which agent received a message, even with two vendors at work.

use crate::support::{Fake, events, rejected, stdout, wait_until};

#[test]
fn native_child_ids_are_visible_without_replacing_the_recorded_parent() {
    for db in [
        None,
        crate::support::database::server().map(|s| s.new_database("native_children")),
    ] {
        crate::support::database::record_new_fakes_in(db.as_deref());
        let fake = Fake::without_vendor();
        crate::support::database::record_new_fakes_in(None);
        let streams = [
            (
                "codex",
                r#"{"type":"thread.started","thread_id":"parent"}
{"type":"item.started","item":{"type":"collab_tool_call","id":"a","receiver_thread_ids":[]}}
{"type":"item.completed","item":{"type":"collab_tool_call","id":"a","receiver_thread_ids":["child","child",""]}}
{"type":"turn.completed"}"#,
            ),
            (
                "claude",
                r#"{"type":"system","subtype":"init","session_id":"parent"}
{"type":"assistant","parent_tool_use_id":"a","session_id":"child","message":{"content":[]}}
{"type":"result","session_id":"parent","result":"done"}"#,
            ),
            (
                "agy",
                r#"{"event":"init","conversation_id":"parent"}
{"event":"step_update","step_update":{"step_index":1,"state":"ACTIVE","step_type":"subagent","subagent_info":{"subagents":[]}}}
{"event":"step_update","step_update":{"step_index":1,"state":"DONE","step_type":"subagent","subagent_info":{"subagents":[{"conversation_id":"child"}]}}}
{"event":"step_update","step_update":{"step_index":2,"state":"DONE","conversation_id":"child"}}"#,
            ),
        ];
        for (i, (vendor, body)) in streams.iter().enumerate() {
            fake.install(vendor);
            fake.set("stdout", &format!("{body}\nstream-ended\n"));
            fake.set("hold", "");
            let mut child = fake.spawn_with(
                &["run", "--purpose", &format!("ask-{vendor}"), "task"],
                &[("SUPER_CODE_JOB", "1")],
            );
            let sessions = || events(&fake.stdout_of(&["sessions", "1"]));
            wait_until("vendor stream stored", || {
                sessions().len() > i
                    && fake
                        .stdout_of(&["show", &(i + 1).to_string(), "--raw"])
                        .contains("stream-ended")
            });
            let live = sessions();
            let watched = fake.stdout_of(&["watch", "--once"]);
            fake.release();
            assert!(child.wait().unwrap().success());
            assert!(watched.contains(" session_id=parent "), "{watched}");
            assert!(watched.contains(" native_session_ids=child "), "{watched}");
            let ended = sessions();
            assert_eq!(ended.len(), i + 1);
            for row in [&live[i], &ended[i], &fake.record(&(i + 1).to_string())] {
                assert_eq!(row["session_id"], "parent", "{row}");
                assert_eq!(
                    row["native_session_ids"],
                    serde_json::json!(["child"]),
                    "{row}"
                );
            }
        }
    }
}

#[test]
fn a_successor_can_review_earlier_workers_and_pending_messages_after_the_owner_exits() {
    let fake = crate::support::job::ready(crate::support::job::VALIDATION);
    crate::support::job::commit_base(&fake);
    let packets = fake.start_job();
    let (owner, tree) = &packets[0];
    let dir = fake.job_file("o1");
    let env = [
        ("SUPER_CODE_PACKET", dir.to_str().unwrap()),
        ("SUPER_CODE_RUN", &owner.to_string()),
    ];
    fake.set(
        "stdout-3",
        r#"{"type":"result","session_id":"late-worker","result":"Finished the edit"}
"#,
    );
    fake.set("hold", "");
    let mut worker = fake.spawn_with(
        &[
            "run",
            "--tier",
            "standard",
            "--cwd",
            tree.to_str().unwrap(),
            "write",
        ],
        &env,
    );
    wait_until("worker identifies its session", || {
        fake.stdout_of(&["sessions", "1"]).contains("late-worker")
    });
    fake.stdout_of(&["message", "3", "Keep the existing tests."]);
    fake.rejects(&["packets", "wait", "1", "--timeout", "0"], "still at work");
    assert!(fake.packets("show").contains("o1 status=running"));
    fake.release();
    assert!(worker.wait().unwrap().success());
    fake.rejects(&["message", &owner.to_string(), "late"], "packets wait 1");
    let waited = fake.packets("wait");
    assert!(
        waited.contains("late-worker") && waited.contains("super-code sessions 1"),
        "{waited}"
    );
    fake.set(
        "act",
        r#"super-code inbox --peek 3 > "$FAKE_STATE/${SUPER_CODE_PACKET##*/}-mail" 2>&1"#,
    );
    let next = fake.start_job();
    assert_eq!(next[0].1, *tree);
    assert!(
        fake.read_state("o1-mail")
            .contains("Keep the existing tests.")
    );
    assert!(fake.read_state("o2-mail").contains("descendants"));
    assert_eq!(fake.record("3")["final_message"], "Finished the edit");
    assert_eq!(events(&fake.stdout_of(&["sessions", "1"]))[2]["unread"], 1);
}

#[test]
fn messages_follow_run_numbers_across_vendors_and_show_unread_until_the_agent_polls() {
    exchange(None);
    if let Some(server) = crate::support::database::server() {
        exchange(Some(&server.new_database("messages")));
    }
}

#[test]
fn even_a_fresh_session_cannot_fork_an_active_assignment() {
    for db in [
        None,
        crate::support::database::server().map(|s| s.new_database("continuation")),
    ] {
        crate::support::database::record_new_fakes_in(db.as_deref());
        let fake = Fake::replaying("codex", "codex_tool.jsonl");
        crate::support::database::record_new_fakes_in(None);
        fake.stdout_of(&["run", "--purpose", "ask-codex", "Begin"]);
        fake.set("stdout-2", "");
        fake.set("stdout-3", "");
        // An unexpected extra launch releases the held call to fail promptly.
        fake.set(
            "act",
            r#"if ! mkdir "$FAKE_STATE/claimed"; then rm -f "$FAKE_STATE/hold"; fi"#,
        );
        for (held, id) in [
            (vec!["run", "--resume", "1", "Next"], "2"),
            (vec!["run", "--resume", "2", "--fresh", "Next"], "3"),
        ] {
            fake.set("hold", "");
            let mut run = fake.spawn_super_code(&held);
            let claim = fake.path("state/claimed");
            wait_until("the continuation runs", || claim.is_dir());
            fake.rejects(
                &["run", "--resume", "1", "--fresh", "Again"],
                "this session is active",
            );
            fake.rejects(&["run", "--resume", "1", "Again"], "this session is active");
            fake.release();
            assert!(run.wait().unwrap().success());
            assert_eq!(fake.record(id)["status"], "completed");
            std::fs::remove_dir(claim).unwrap();
        }
        assert!(fake.record("3")["session_id"].is_null());
    }
}

fn exchange(database: Option<&str>) {
    crate::support::database::record_new_fakes_in(database);
    let fake = Fake::replaying("codex", "codex_tool.jsonl");
    crate::support::database::record_new_fakes_in(None);
    fake.install("claude");
    fake.set("stdout-2", &crate::support::streams::claude_stream("done"));
    fake.set("hold", "");
    let job = ("SUPER_CODE_JOB", "7");
    let run = |purpose| ["run", "--purpose", purpose, "work"];
    let mut first = fake.spawn_with(&run("ask-codex"), &[job]);
    let sessions = || events(&fake.stdout_of(&["sessions", "7"]));
    let opened = |row: &serde_json::Value| row["session_id"].is_string();
    let ready = |index: usize| sessions().get(index).is_some_and(opened);
    wait_until("first session", || ready(0));
    let env = [job, ("SUPER_CODE_RUN", "1")];
    let mut second = fake.spawn_with(&run("ask-claude"), &env);
    wait_until("second session", || ready(1));
    let records = sessions();
    assert_eq!(records[0]["cli"], "codex");
    assert_eq!(records[1]["cli"], "claude");
    assert_eq!(records[1]["parent"], 1);
    let session = "00000000-0000-4000-8000-000000000103";
    assert_eq!(records[0]["session_id"], session);
    assert!(fake.stdout_of(&["sessions", "8"]).is_empty());
    let body = "Change scope — déjà vu.\nInclude \"unit tests\".";
    let queued = events(&fake.stdout_of(&["message", "2", body]));
    assert_eq!(queued[0]["status"], "queued");
    let agent = |id: &str, args: &[&str]| {
        let mut command = fake.super_code(args);
        command.env("SUPER_CODE_RUN", id);
        command
    };
    fake.rejects(&["inbox"], "Use --peek");
    rejected(agent("2", &["sessions", "8"]), "its own job");
    rejected(agent("2", &["message", "1", "hijack"]), "descendants");
    rejected(agent("2", &["inbox", "--peek", "1"]), "descendants");
    stdout(agent("1", &["message", "2", "second"]));
    assert!(fake.stdout_of(&["inbox", "--peek", "1"]).is_empty());
    let preview = events(&fake.stdout_of(&["inbox", "--peek", "2"]));
    assert_eq!(preview[0]["body"], body);
    assert_eq!(preview[1]["sender"], 1);
    assert_eq!(sessions()[1]["unread"], 2);
    let mail = || stdout(agent("2", &["inbox"]));
    assert_eq!(events(&mail()), preview);
    assert_eq!(sessions()[1]["unread"], 0);
    assert!(mail().is_empty());
    let history = events(&fake.stdout_of(&["inbox", "--peek", "2", "--all"]));
    assert!(history[1]["read_at"].is_string());
    let parent_message = history[1]["id"].to_string();
    rejected(
        agent("1", &["reply", &parent_message, "forge"]),
        "not in your inbox",
    );
    stdout(agent("2", &["reply", &parent_message, "On it."]));
    stdout(agent("2", &["message", "parent", "Tests passed."]));
    let answers = events(&stdout(agent("1", &["inbox"])));
    assert_eq!(answers[0]["in_reply_to"], history[1]["id"]);
    assert_eq!(answers[0]["sender"], 2);
    assert_eq!(answers[1]["body"], "Tests passed.");
    assert!(answers[1].get("in_reply_to").is_none());
    rejected(
        agent("2", &["message", "lead", "Where?"]),
        "no recorded lead",
    );
    let late = events(&fake.stdout_of(&["message", "1", "Also check the logs."]));
    fake.release();
    assert!(first.wait().unwrap().success());
    assert!(second.wait().unwrap().success());
    fake.rejects(&["message", "1", "late"], "run --resume 1");
    assert_eq!(sessions().len(), 2);

    // The claim starts before the vendor reports the resumed session.
    fake.set("hold", "");
    let mut continuation = fake.spawn_super_code(&["run", "--resume", "1", "Continue"]);
    wait_until("continuation claims session", || sessions().len() == 3);
    let inherited = events(&stdout(agent("3", &["inbox", "--peek", "1"])));
    assert_eq!(inherited[0]["id"], late[0]["message"]);
    assert_eq!(sessions()[0]["unread"], 1);
    rejected(
        agent("3", &["reply", &inherited[0]["id"].to_string(), "forge"]),
        "not in your inbox",
    );
    let busy = fake.refused(&["run", "--resume", "1", "Again"], 1);
    fake.release();
    continuation.wait().expect("resumed run ends");
    assert!(busy.contains("this session is active") && busy.contains("message"));
    assert_eq!(sessions().len(), 3);
}
