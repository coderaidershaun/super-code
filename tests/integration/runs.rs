//! Provides the tests of a run's life as a process — stopped by its timeout, a
//! signal, a kill or a halt, followed while it goes, its tokens counted as they come
//! — to support runs that a person can stop and watch so that no vendor or tool is
//! left working unwatched and no run loses its record.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::support::{Fake, events, only, timed_out, types, wait_until};

/// True while process `pid` exists.
fn is_alive(pid: &str) -> bool {
    std::process::Command::new("kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn kill(pid: &str) {
    let _ = std::process::Command::new("kill")
        .args(["-9", pid])
        .stderr(std::process::Stdio::null())
        .status();
}

/// The pid of the tool the fake vendor's act started.
fn tool(fake: &Fake) -> String {
    std::fs::read_to_string(fake.path("state/tool"))
        .expect("the tool's pid")
        .trim()
        .to_owned()
}

#[test]
fn a_run_that_passes_its_timeout_is_stopped_with_the_tools_its_vendor_started() {
    let hanging = || {
        let fake = Fake::replaying("codex", "codex_tool.jsonl");
        // The vendor ends at once when asked; the tool it started does not.
        fake.set(
            "act",
            "(trap '' TERM; sleep 900) >/dev/null 2>&1 &\necho $! > \"$FAKE_STATE/tool\"\n",
        );
        fake.set("sleep", "900");
        fake
    };
    let started = Instant::now();

    // The vendor wrote all it had to say and started its tool, then hung.
    let (fake, output) = timed_out(&hanging, "ask-codex", &|fake, stream| {
        fake.path("state/tool").is_file() && stream.contains("\"final_message\":\"done\"")
    });

    let pid = tool(&fake);
    let survived = is_alive(&pid);
    kill(&pid);
    assert!(!survived, "the tool outlived the run that was stopped");
    assert_eq!(
        output.status.code(),
        Some(1),
        "a run stopped by its timeout exits 1"
    );
    assert!(
        started.elapsed() < Duration::from_secs(300),
        "the vendor was not stopped"
    );
    let events = events(&String::from_utf8_lossy(&output.stdout));
    let message = events
        .iter()
        .rfind(|event| event["type"] == "error")
        .and_then(|error| error["message"].as_str())
        .expect("an error event");
    assert!(
        message.starts_with("the run passed its timeout of ")
            && message.ends_with(" s and was stopped"),
        "the error says why: {message}"
    );
    let result = only(&events, "result");
    assert_eq!(
        (
            &result["status"],
            &result["final_message"],
            &result["session_id"]
        ),
        (
            &json!("killed"),
            &json!("done"),
            &json!("00000000-0000-4000-8000-000000000103")
        ),
        "the result keeps what the vendor said"
    );
    assert!(
        fake.stdout_of(&["runs"])
            .starts_with("purpose=ask-codex label=- run=1 status=killed vendor=codex "),
        "the run is listed as killed"
    );
}

/// A codex run that holds until released, started in the background once
/// it is recorded as running.
fn held(fake: &Fake) -> std::process::Child {
    fake.set("hold", "");
    let child = fake.spawn_super_code(&["run", "--purpose", "ask-codex", "x"]);
    wait_until("the run is recorded as running", || {
        fake.stdout_of(&["runs"]).contains("status=running")
    });
    child
}

#[test]
fn a_run_stopped_by_a_signal_a_kill_or_a_halt_keeps_its_record_and_one_that_ends_is_followed() {
    // A terminate signal stops the vendor and closes the run as killed.
    let fake = Fake::replaying("codex", "codex_tool.jsonl");
    let mut recorder = held(&fake);
    let signalled = std::process::Command::new("kill")
        .args(["-s", "TERM", &recorder.id().to_string()])
        .status()
        .expect("send the signal");
    assert!(signalled.success(), "the signal was sent");
    let exit = recorder.wait().expect("reap super-code");
    assert_eq!(exit.code(), Some(1), "a run stopped by a signal exits 1");
    let record = fake.record("1");
    assert!(
        record["status"] == "killed" && record["ended_at"].is_string(),
        "the signalled run is closed as killed: {record}"
    );
    let stored = events(&fake.stdout_of(&["show", "1", "--events"]));
    let error = stored
        .iter()
        .rfind(|event| event["type"] == "error")
        .expect("an error event");
    assert_eq!(
        error["message"], "super-code was interrupted and stopped the vendor",
        "the signalled run says why"
    );
    assert_eq!(
        only(&stored, "result")["status"],
        "killed",
        "the signalled run's result"
    );

    // A recorder killed outright leaves its row, its events and its session.
    let fake = Fake::replaying("codex", "codex_tool.jsonl");
    let mut recorder = held(&fake);
    wait_until("the whole stream reaches the store", || {
        fake.stdout_of(&["show", "1", "--events"])
            .contains("\"done\"")
    });
    recorder.kill().expect("kill super-code");
    recorder.wait().expect("reap super-code");
    fake.release();
    let record = fake.record("1");
    assert_eq!(
        (
            &record["status"],
            &record["session_id"],
            &record["ended_at"]
        ),
        (
            &json!("killed"),
            &json!("00000000-0000-4000-8000-000000000103"),
            &Value::Null
        ),
        "a killed recorder's run is killed, with its session"
    );
    assert_eq!(
        types(&events(&fake.stdout_of(&["show", "1", "--events"]))),
        [
            "started",
            "session",
            "text",
            "tool_call",
            "tool_result",
            "text"
        ],
        "a killed recorder's events are kept"
    );
    assert_eq!(
        fake.stdout_of(&["follow", "1"]).lines().count(),
        6,
        "follow of a killed run ends"
    );

    // A halt stops a live run within seconds.
    let fake = Fake::replaying("codex", "codex_tool.jsonl");
    let mut child = held(&fake);
    let raised = Instant::now();
    fake.refused(
        &[
            "halt",
            "raise",
            "config-broken",
            "the config names a model that is gone",
        ],
        3,
    );
    let status = child.wait().expect("the run ends");
    fake.release();
    assert!(
        raised.elapsed() < Duration::from_secs(120),
        "the halt stopped the run too late"
    );
    assert_eq!(status.code(), Some(3), "a run stopped by a halt exits 3");
    assert_eq!(
        fake.record("1")["status"],
        "killed",
        "a run stopped by a halt is killed"
    );
    assert!(
        fake.stdout_of(&["show", "1", "--events"])
            .contains("stopped by the halt config-broken"),
        "the run names the halt"
    );

    // A vendor ended by a signal fails, and says so.
    let fake = Fake::replaying("codex", "codex_tool.jsonl");
    fake.set("act", "kill -9 $PPID\n");
    fake.super_code(&["run", "--purpose", "ask-codex", "x"])
        .assert()
        .failure();
    let stored = events(&fake.stdout_of(&["show", "1", "--events"]));
    let error = stored
        .iter()
        .rfind(|event| event["type"] == "error")
        .expect("an error event");
    assert_eq!(
        (&fake.record("1")["status"], &error["message"]),
        (&json!("failed"), &json!("`codex` was ended by a signal")),
        "a vendor ended by a signal"
    );

    // `follow` prints a live run to its end.
    let fake = Fake::replaying("codex", "codex_tool.jsonl");
    let mut recorder = held(&fake);
    wait_until("the whole stream reaches the store", || {
        fake.stdout_of(&["show", "1", "--events"])
            .contains("\"done\"")
    });
    let follower = std::thread::scope(|scope| {
        let follower = scope.spawn(|| fake.stdout_of(&["follow"]));
        // Two polls of `follow` while the run is live and has nothing new.
        std::thread::sleep(Duration::from_millis(500));
        fake.release();
        follower.join().expect("follow ends")
    });
    recorder.wait().expect("reap super-code");
    let followed = events(&follower);
    assert_eq!(
        types(&followed).first(),
        Some(&"started"),
        "follow starts at the start"
    );
    assert_eq!(
        only(&followed, "result")["status"],
        "completed",
        "follow ends with the result"
    );
    assert_eq!(followed.len(), 7, "follow prints every event once");

    // A run ends with its vendor, though a tool still holds its output open,
    // and the vendor is not told the repository of a hook super-code runs under.
    let fake = Fake::replaying("codex", "codex_tool.jsonl");
    fake.set("act", "sleep 600 &\necho $! > \"$FAKE_STATE/tool\"\n");
    let started = Instant::now();
    let output = fake
        .super_code(&["run", "--purpose", "ask-codex", "x"])
        .env("GIT_DIR", fake.path("elsewhere/.git"))
        .env("GIT_WORK_TREE", fake.path("elsewhere"))
        .output()
        .expect("super-code runs");
    let waited = started.elapsed();
    kill(&tool(&fake));
    assert!(
        waited < Duration::from_secs(120),
        "the run waited {waited:?} for a tool"
    );
    assert_eq!(
        only(&events(&String::from_utf8_lossy(&output.stdout)), "result")["status"],
        "completed",
        "the run ended with its vendor"
    );
    let environment = fake.environment();
    assert!(
        !environment.contains("GIT_DIR=") && !environment.contains("GIT_WORK_TREE="),
        "the agent's git would act on another repository: {environment}"
    );
}

const HALT_LINE: &str = "super-code HALT: config-broken: the config names a model that is gone\n";

#[test]
fn a_halt_refuses_every_command_that_starts_work_until_a_person_clears_it() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.write_config(
        "default",
        "ask-claude: { vendor: claude, model: haiku, effort: low }\n\
         system-1: { vendor: claude, model: haiku, effort: low }\n",
    );
    fake.refused(&["halt", "raise", "Not A Code", "x"], 2);
    assert_eq!(
        fake.stdout_of(&["halt", "show", "--all"]),
        "",
        "a bad code raises nothing"
    );

    assert_eq!(
        fake.refused(
            &[
                "halt",
                "raise",
                "config-broken",
                "the config names a model that is gone"
            ],
            3
        ),
        HALT_LINE,
        "a raised halt prints its line and exits 3"
    );
    let shown = fake.stdout_of(&["halt", "show"]);
    assert!(
        shown.starts_with("halt=config-broken message=\"the config names a model")
            && shown.contains("raised_by_run=- "),
        "halt show: {shown}"
    );
    assert!(
        fake.stdout_of(&["watch", "--once"])
            .starts_with("HALT halt=config-broken"),
        "watch --once shows the halt first"
    );

    let commands: [&[&str]; 5] = [
        &["run", "--purpose", "ask-claude", "x"],
        &[
            "decision",
            "--prompt",
            "x",
            "--format",
            r#"{"type":"object"}"#,
        ],
        &["prompt", "--vendor", "claude", "x"],
        &["start", "--vendor", "claude", "x"],
        &["orchestrators", "a brief"],
    ];
    for args in commands {
        assert_eq!(
            fake.refused(args, 3),
            HALT_LINE,
            "refused while the halt is open: {args:?}"
        );
    }
    assert_eq!(fake.calls(), 0, "no vendor may start");
    assert_eq!(fake.stdout_of(&["runs"]), "", "no run may be recorded");

    assert_eq!(
        fake.refused(&["halt", "clear"], 1),
        "error: the halt was not cleared: only a person at a terminal can clear a halt; run this \
         command in a terminal\n",
        "only a terminal can clear a halt"
    );
    assert!(
        fake.stdout_of(&["halt", "show"]).contains("config-broken"),
        "the halt stays open"
    );

    let inside = Fake::without_vendor();
    inside
        .super_code(&["halt", "raise", "seen-by-agent", "a step cannot run"])
        .env("SUPER_CODE_RUN", "7")
        .assert()
        .code(3);
    assert!(
        inside
            .stdout_of(&["halt", "show"])
            .contains("raised_by_run=7 "),
        "a halt raised from inside a run names it"
    );
}
