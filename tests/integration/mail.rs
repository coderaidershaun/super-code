//! Provides end-to-end mail tests, to support agents using different vendors so that
//! peer replies and lead receipts survive interrupted readers and changed sessions.

use std::process::{Child, Stdio};

use crate::support::{Fake, assert_has, database, events, rejected, stdout, streams, wait_until};

fn project(url: Option<&str>) -> Fake {
    database::record_new_fakes_in(url);
    let fake = Fake::replaying("codex", "codex_tool.jsonl");
    database::record_new_fakes_in(None);
    fake.install("claude");
    fake.write_config(
        "default",
        "code-lead: { vendor: claude, model: opus, effort: high }
ask-codex: { vendor: codex, model: gpt-5.6-luna, effort: low }
ask-claude: { vendor: claude, model: haiku, effort: low }
system-1: { vendor: claude, model: haiku, effort: low }
",
    );
    fake.set("stdout-2", &streams::claude_stream("done"));
    fake.set("hold", "");
    fake.stdout_of(&["start", "--vendor", "claude", "One job"]);
    fake
}

fn spawn(fake: &Fake, purpose: &str, job: &str) -> Child {
    let calls = fake.calls();
    let mut child = fake.spawn_with(
        &["run", "--purpose", purpose, "work"],
        &[("SUPER_CODE_JOB", job)],
    );
    wait_until("the vendor starts", || {
        assert!(child.try_wait().unwrap().is_none(), "{purpose} exited");
        fake.calls() > calls
    });
    child
}

fn agent(fake: &Fake, run: &str, args: &[&str]) -> assert_cmd::Command {
    let mut command = fake.super_code(args);
    command.env("SUPER_CODE_RUN", run);
    command
}

#[test]
fn codex_and_claude_exchange_advisory_messages_while_both_are_running() {
    for url in [
        None,
        database::server().map(|s| s.new_database("peer_mail")),
    ] {
        let fake = project(url.as_deref());
        // The vendor commands inherit their identities from the real recorder.
        fake.set(
            "act",
            r#"
        exec 2>> "$FAKE_STATE/mail-errors"
        case "$SUPER_CODE_RUN" in
            1)
                super-code inbox --wait 120 > "$FAKE_STATE/codex-mail"
                id=$(sed -E 's/.*"id":([0-9]+).*/\1/' "$FAKE_STATE/codex-mail")
                super-code reply "$id" "I used the new name" > "$FAKE_STATE/reply"
                ;;
            2)
                super-code message --peer 1 "The schema changed" > "$FAKE_STATE/request"
                super-code inbox --wait 120 > "$FAKE_STATE/claude-mail"
                ;;
        esac
        touch "$FAKE_CALL/exchanged"
        "#,
        );
        let mut codex = spawn(&fake, "ask-codex", "1");
        let mut claude = spawn(&fake, "ask-claude", "1");
        wait_until("the peer conversation finishes", || {
            fake.path("state/call-1/exchanged").exists()
                && fake.path("state/call-2/exchanged").exists()
        });
        let errors = fake.read_state("mail-errors");
        assert!(errors.is_empty(), "{errors}");
        let request = &events(&fake.read_state("request"))[0];
        let answer = &events(&fake.read_state("reply"))[0];
        let to_codex = &events(&fake.read_state("codex-mail"))[0];
        let to_claude = &events(&fake.read_state("claude-mail"))[0];
        assert_eq!(to_codex["id"], request["message"]);
        assert_eq!(to_codex["sender"], 2);
        assert_eq!(to_codex["body"], "The schema changed");
        assert_eq!(to_claude["id"], answer["message"]);
        assert_eq!(to_claude["sender"], 1);
        assert_eq!(to_claude["in_reply_to"], request["message"]);
        assert_eq!(to_claude["body"], "I used the new name");
        for note in [request, answer, to_codex, to_claude] {
            assert_eq!(note["peer"], true, "{note}");
        }
        for id in ["1", "2"] {
            let prompt = fake.record(id)["prompt"].as_str().unwrap().to_owned();
            assert_has(
                &prompt,
                &["super-code reply", "super-code message --peer", "advisory"],
            );
        }
        let run = |args: &[&str]| agent(&fake, "1", args);
        rejected(run(&["message", "2", "steer"]), "descendants");
        rejected(run(&["inbox", "--peek", "2"]), "descendants");
        rejected(run(&["message", "--peer", "1", "self"]), "another agent");
        rejected(
            run(&["message", "--peer", "lead", "wrong route"]),
            "run number",
        );
        rejected(run(&["message", "parent", "root"]), "no recorded parent");
        fake.rejects(&["message", "--peer", "2", "host"], "recorded agent");

        fake.set("stdout-3", &streams::claude_stream("decision"));
        let mut decision = spawn(&fake, "system-1", "1");
        rejected(
            run(&["message", "--peer", "3", "steer"]),
            "structured decision",
        );
        rejected(
            agent(&fake, "3", &["message", "--peer", "1", "impostor"]),
            "structured decision",
        );
        fake.stdout_of(&["start", "--vendor", "claude", "Other job"]);
        let mut other = spawn(&fake, "ask-codex", "2");
        rejected(run(&["message", "--peer", "4", "leak"]), "your own job");
        rejected(
            agent(
                &fake,
                "4",
                &["reply", &request["message"].to_string(), "leak"],
            ),
            "not in your inbox",
        );
        fake.release();
        for child in [&mut codex, &mut claude, &mut decision, &mut other] {
            assert!(child.wait().unwrap().success());
        }
        rejected(run(&["message", "lead", "late"]), "run 1 ended");
    }
}

#[test]
fn only_code_leads_of_the_same_master_can_coordinate_across_jobs() {
    for url in [
        None,
        database::server().map(|s| s.new_database("managed_mail")),
    ] {
        let fake = project(url.as_deref());
        fake.write_config(
            "second",
            "code-lead: { vendor: codex, model: gpt-5.6-luna, effort: low }\n",
        );
        fake.set("stdout", "");
        fake.set("stdout-2", "");
        fake.stdout_of(&["master", "start", "Plan the release"]);
        fake.stdout_of(&["master", "add", "1", "API", "Plan the endpoint"]);
        fake.stdout_of(&[
            "master",
            "add",
            "1",
            "Client",
            "--config",
            "second",
            "Plan the client",
        ]);
        fake.stdout_of(&["master", "start", "Other work"]);
        fake.stdout_of(&["master", "add", "2", "Docs", "Plan the guide"]);
        fake.stdout_of(&["master", "launch", "1"]);
        fake.stdout_of(&["master", "launch", "2"]);
        wait_until("all code-leads start", || fake.calls() == 3);
        let first_run =
            |job: &str| events(&fake.stdout_of(&["sessions", job]))[0]["run"].to_string();
        let api = first_run("2");
        let client = first_run("3");
        let docs = first_run("4");
        let mut separate = spawn(&fake, "ask-codex", "1");
        let unlinked = first_run("1");
        let mut worker = spawn(&fake, "ask-codex", "2");
        let worker_id = events(&fake.stdout_of(&["sessions", "2"]))[1]["run"].to_string();
        let from_api = |args: &[&str]| agent(&fake, &api, args);
        let contacts = events(&stdout(from_api(&["sessions", "2", "--peers"])));
        assert_eq!(
            contacts,
            [serde_json::json!({
                "master":1, "job":"3", "label":"Client", "run":client.parse::<i64>().unwrap(), "vendor":"codex"
            })]
        );
        rejected(
            agent(&fake, &worker_id, &["sessions", "2", "--peers"]),
            "only the active code-lead",
        );
        rejected(from_api(&["sessions", "3", "--peers"]), "its own job");
        assert!(
            fake.record(&api)["prompt"]
                .as_str()
                .unwrap()
                .contains("Only managed code-leads")
        );
        fake.stdout_of(&[
            "message",
            &api,
            &format!("Coordinate with code-lead {client}"),
        ]);
        let intro = events(&stdout(from_api(&["inbox"])));
        assert!(intro[0]["sender"].is_null());
        let request = events(&stdout(from_api(&["message", "--peer", &client, "Use v2"])));
        let note = events(&stdout(agent(&fake, &client, &["inbox"])));
        assert_eq!(note[0]["body"], "Use v2");
        assert_eq!(note[0]["peer"], true);
        let id = request[0]["message"].to_string();
        stdout(agent(&fake, &client, &["reply", &id, "Agreed"]));
        let answer = events(&stdout(from_api(&["inbox"])));
        assert_eq!(answer[0]["in_reply_to"].to_string(), id);
        assert_eq!(answer[0]["peer"], true);
        assert_eq!(answer[0]["body"], "Agreed");
        assert_has(
            fake.record(&worker_id)["prompt"].as_str().unwrap(),
            &[
                "message parent",
                "sessions --include-lead",
                "message --peer",
                "interactive master",
            ],
        );
        stdout(agent(
            &fake,
            &worker_id,
            &["message", "--peer", &api, "Ready for review"],
        ));
        let report = events(&stdout(from_api(&["inbox"])));
        assert_eq!(report[0]["body"], "Ready for review");
        assert_eq!(report[0]["sender"].to_string(), worker_id);
        rejected(from_api(&["sessions", "3"]), "its own job");
        rejected(from_api(&["inbox", "--peek", &client]), "descendants");
        rejected(from_api(&["message", &client, "steer"]), "descendants");
        for (sender, recipient) in [(&client, &worker_id), (&worker_id, &client)] {
            rejected(
                agent(&fake, sender, &["message", "--peer", recipient, "leak"]),
                "same master",
            );
        }
        for target in [&docs, &unlinked] {
            rejected(
                from_api(&["message", "--peer", target, "leak"]),
                "same master",
            );
            rejected(
                agent(&fake, target, &["reply", &id, "forge"]),
                "not in your inbox",
            );
        }
        fake.release();
        assert!(separate.wait().unwrap().success());
        assert!(worker.wait().unwrap().success());
        fake.wait_for_runs_to_end();
        fake.rejects(&["message", &api, "late update"], "master status 1");
    }
}

#[test]
fn equal_job_and_run_numbers_in_a_shared_store_never_share_mail_or_receipts() {
    let Some(server) = database::server() else {
        return;
    };
    let url = server.new_database("isolated_mail");
    let first = project(Some(&url));
    let second = project(Some(&url));
    let mut writer = spawn(&first, "ask-codex", "1");
    let mut unrelated = spawn(&second, "ask-codex", "1");
    let sent = stdout(agent(&first, "1", &["message", "lead", "Private question"]));
    let id = events(&sent)[0]["message"].to_string();
    let mail = ["inbox", "--lead", "1"];
    assert!(second.stdout_of(&mail).is_empty());
    second.rejects(
        &["reply", &id, "--lead", "1", "forged"],
        "not in your inbox",
    );
    assert_eq!(
        events(&first.stdout_of(&mail))[0]["body"],
        "Private question"
    );
    first.stdout_of(&["reply", &id, "--lead", "1", "Private answer"]);
    assert!(stdout(agent(&second, "1", &["inbox"])).is_empty());
    assert_eq!(
        events(&stdout(agent(&first, "1", &["inbox"])))[0]["body"],
        "Private answer"
    );
    first.release();
    second.release();
    assert!(writer.wait().unwrap().success());
    assert!(unrelated.wait().unwrap().success());
}

#[test]
fn the_lead_mailbox_survives_a_broken_pipe_and_only_replies_to_live_senders() {
    for url in [
        None,
        database::server().map(|s| s.new_database("lead_mail")),
    ] {
        let fake = project(url.as_deref());
        fake.stdout_of(&["start", "--vendor", "claude", "Other job"]);
        let mut codex = spawn(&fake, "ask-codex", "1");
        let run = |args: &[&str]| agent(&fake, "1", args);
        let lead = || events(&fake.stdout_of(&["sessions", "1", "--include-lead"]))[0].clone();
        let mail = ["inbox", "--lead", "1"];
        let ask =
            events(&fake.stdout_of(&["message", "1", "Any blockers?"]))[0]["message"].to_string();
        let answer = events(&stdout(run(&["reply", &ask, "Schema changed."])));
        let response = answer[0]["message"].to_string();
        assert_eq!(answer[0]["lead"], "1");
        assert!(answer[0]["run"].is_null());
        assert_eq!(lead()["unread"], 1);
        rejected(run(&mail), "only the interactive");
        rejected(
            run(&["reply", &response, "--lead", "1", "forge"]),
            "only the interactive",
        );
        rejected(agent(&fake, "invalid", &mail), "SUPER_CODE_RUN");
        fake.rejects(
            &["reply", &response, "--lead", "2", "forge"],
            "not in your inbox",
        );
        assert!(fake.stdout_of(&["inbox", "--lead", "2"]).is_empty());

        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let failed = fake
            .command(&mail)
            .stdout(Stdio::from(writer))
            .output()
            .unwrap();
        assert!(!failed.status.success());
        assert_eq!(lead()["unread"], 1);
        let received = events(&fake.stdout_of(&mail));
        assert_eq!(received[0]["in_reply_to"].to_string(), ask);
        assert_eq!(received[0]["body"], "Schema changed.");
        assert_eq!(lead()["unread"], 0);
        assert!(fake.stdout_of(&mail).is_empty());
        fake.stdout_of(&["reply", &response, "--lead", "1", "Use the new name"]);
        let to_run = events(&stdout(run(&["inbox"])));
        assert_eq!(to_run[1]["in_reply_to"].to_string(), response);
        assert!(to_run[1]["sender"].is_null());
        assert_eq!(to_run[1]["body"], "Use the new name");

        // The recorder owns the job identity even if an agent changes its job hint.
        let mut command = run(&["message", "lead", "Finished the change"]);
        command.env("SUPER_CODE_JOB", "2");
        let sent = events(&stdout(command));
        assert_eq!(sent[0]["lead"], "1");
        fake.release();
        assert!(codex.wait().unwrap().success());
        assert_eq!(lead()["unread"], 1);
        let history = events(&fake.stdout_of(&["inbox", "--lead", "1", "--all"]));
        assert!(history[0]["read_at"].is_string());
        assert_eq!(history[1]["body"], "Finished the change");
        fake.rejects(
            &[
                "reply",
                &history[1]["id"].to_string(),
                "--lead",
                "1",
                "late",
            ],
            "run 1 ended",
        );
        let started = std::time::Instant::now();
        assert!(
            fake.stdout_of(&["inbox", "--lead", "1", "--wait", "1"])
                .is_empty()
        );
        assert!(started.elapsed() >= std::time::Duration::from_secs(1));
    }
}
