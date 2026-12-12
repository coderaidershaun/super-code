//! Provides tests of the CLI inbox, to support asynchronous delegation so that
//! a lead knows which agent received a message, even with two vendors at work.

use crate::support::{Fake, events, wait_until};

#[test]
fn messages_follow_run_numbers_across_vendors_and_show_unread_until_the_agent_polls() {
    exchange();
    if let Some(server) = crate::support::database::server() {
        let url = server.new_database("messages");
        crate::support::database::record_new_fakes_in(Some(&url));
        exchange();
        crate::support::database::record_new_fakes_in(None);
    }
}

fn exchange() {
    let fake = Fake::replaying("codex", "codex_tool.jsonl");
    fake.install("claude");
    fake.set("hold", "");
    let mut first = fake.spawn_with(
        &["run", "--purpose", "ask-codex", "parent"],
        &[("SUPER_CODE_JOB", "7")],
    );
    let sessions = || events(&fake.stdout_of(&["sessions", "7"]));
    wait_until("vendor session", || {
        sessions()
            .first()
            .is_some_and(|run| run["session_id"].is_string())
    });
    let mut second = fake.spawn_with(
        &["run", "--purpose", "ask-claude", "child"],
        &[("SUPER_CODE_JOB", "7"), ("SUPER_CODE_RUN", "1")],
    );
    wait_until("second agent", || sessions().len() == 2);
    let records = sessions();
    assert_eq!(records[0]["cli"], "codex");
    assert_eq!(records[1]["cli"], "claude");
    assert_eq!(records[1]["parent"], 1);
    assert_eq!(
        records[0]["session_id"],
        "00000000-0000-4000-8000-000000000103"
    );
    assert!(fake.stdout_of(&["sessions", "8"]).is_empty());
    let body = "Change scope.\nInclude \"unit tests\".";
    let queued = events(&fake.stdout_of(&["message", "2", body]));
    assert_eq!(queued[0]["status"], "queued");
    let agent = |id: &str, args: &[&str]| {
        fake.super_code(args)
            .env("SUPER_CODE_RUN", id)
            .output()
            .expect("agent command")
    };
    assert!(!agent("2", &["message", "1", "hijack"]).status.success());
    assert!(agent("1", &["message", "2", "second"]).status.success());
    assert!(fake.stdout_of(&["inbox", "--peek", "1"]).is_empty());
    let preview = events(&fake.stdout_of(&["inbox", "--peek", "2"]));
    assert_eq!(preview[0]["body"], body);
    assert_eq!(preview[1]["sender"], 1);
    assert_eq!(sessions()[1]["unread"], 2);
    let mail = agent("2", &["inbox"]);
    assert_eq!(events(&String::from_utf8_lossy(&mail.stdout)), preview);
    assert_eq!(sessions()[1]["unread"], 0);
    assert!(agent("2", &["inbox"]).stdout.is_empty());
    let history = events(&fake.stdout_of(&["inbox", "--peek", "2", "--all"]));
    assert!(history[1]["read_at"].is_string());
    fake.release();
    first.wait().expect("first ends");
    second.wait().expect("second ends");
    assert!(
        fake.refused(&["message", "1", "late"], 1)
            .contains("run --resume 1")
    );
    assert_eq!(sessions().len(), 2);

    // Continuing the older run again would open two writers in one session.
    // The claim belongs to the vendor session, even before the CLI reports it.
    fake.set("hold", "");
    let mut continuation = fake.spawn_super_code(&["run", "--resume", "1", "Continue"]);
    wait_until("continuation claims session", || sessions().len() == 3);
    let busy = fake.refused(&["run", "--resume", "1", "Again"], 1);
    fake.release();
    continuation.wait().expect("resumed run ends");
    assert!(busy.contains("this session is active") && busy.contains("message"));
    assert_eq!(sessions().len(), 3);
}
