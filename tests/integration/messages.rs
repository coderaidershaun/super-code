//! Provides tests of the CLI inbox, to support asynchronous delegation so that
//! a lead knows which agent received a message, even with two vendors at work.

use crate::support::{Fake, events, rejected, stdout, wait_until};

#[test]
fn messages_follow_run_numbers_across_vendors_and_show_unread_until_the_agent_polls() {
    exchange(None);
    if let Some(server) = crate::support::database::server() {
        exchange(Some(&server.new_database("messages")));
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
    fake.release();
    assert!(first.wait().unwrap().success());
    assert!(second.wait().unwrap().success());
    fake.rejects(&["message", "1", "late"], "run --resume 1");
    assert_eq!(sessions().len(), 2);

    // The claim starts before the vendor reports the resumed session.
    fake.set("hold", "");
    let mut continuation = fake.spawn_super_code(&["run", "--resume", "1", "Continue"]);
    wait_until("continuation claims session", || sessions().len() == 3);
    let busy = fake.refused(&["run", "--resume", "1", "Again"], 1);
    fake.release();
    continuation.wait().expect("resumed run ends");
    assert!(busy.contains("this session is active") && busy.contains("message"));
    assert_eq!(sessions().len(), 3);
}
