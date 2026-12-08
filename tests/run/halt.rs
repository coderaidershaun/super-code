//! Tests the halt: `halt raise` prints the fixed line and exits 3, every command
//! that starts work refuses while a halt is open, a live run is stopped by it, and
//! only a terminal can clear it.

use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::support::{Fake, stderr_of};

fn project() -> Fake {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");
    fake.write_config(
        "default",
        "ask-claude: { vendor: claude, model: haiku, effort: low }\n\
         system-1: { vendor: claude, model: haiku, effort: low }\n",
    );
    fake
}

const LINE: &str = "super-code HALT: config-broken: the config names a model that is gone\n";

fn raise(fake: &Fake) {
    let assert = fake
        .super_code(&[
            "halt",
            "raise",
            "config-broken",
            "the config names a model that is gone",
        ])
        .assert()
        .code(3);
    assert_eq!(stderr_of(assert.get_output()), LINE);
}

#[test]
fn a_raised_halt_prints_its_line_exits_3_and_is_shown() {
    let fake = project();

    raise(&fake);

    let shown = fake.stdout_of(&["halt", "show"]);
    assert!(shown.starts_with("halt=config-broken message=\"the config names a model"));
    assert!(shown.contains("raised_by_run=- "));
    assert!(
        fake.stdout_of(&["watch", "--once"])
            .starts_with("HALT halt=config-broken")
    );
}

#[test]
fn every_command_that_starts_work_refuses_while_a_halt_is_open() {
    let fake = project();
    raise(&fake);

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
        let assert = fake.super_code(args).assert().code(3);
        assert_eq!(stderr_of(assert.get_output()), LINE, "{args:?}");
    }
    assert_eq!(fake.calls(), 0, "no vendor may start");
    assert_eq!(fake.stdout_of(&["runs"]), "", "no run may be recorded");
}

#[test]
fn a_halt_stops_a_live_run_within_seconds() {
    let fake = project();
    fake.set("sleep", "900");
    let mut child = fake.spawn_super_code(&["run", "--purpose", "ask-claude", "x"]);
    let deadline = Instant::now() + Duration::from_secs(300);
    while !fake.stdout_of(&["runs"]).contains("status=running") {
        assert!(Instant::now() < deadline, "the run never started");
        thread::sleep(Duration::from_millis(50));
    }

    let raised = Instant::now();
    raise(&fake);
    let status = child.wait().expect("the run ends");

    assert!(
        raised.elapsed() < Duration::from_secs(120),
        "stopped too late"
    );
    assert_eq!(status.code(), Some(3));
    let record: Value =
        serde_json::from_str(&fake.stdout_of(&["show", "1", "--json"])).expect("json");
    assert_eq!(record["status"], "killed");
    let events = fake.stdout_of(&["show", "1", "--events"]);
    assert!(events.contains("stopped by the halt config-broken"));
}

#[test]
fn a_halt_raised_from_inside_a_run_names_that_run() {
    let fake = project();

    fake.super_code(&["halt", "raise", "seen-by-agent", "a step cannot run"])
        .env("SUPER_CODE_RUN", "7")
        .assert()
        .code(3);

    assert!(
        fake.stdout_of(&["halt", "show"])
            .contains("raised_by_run=7 ")
    );
}

#[test]
fn only_a_terminal_can_clear_a_halt() {
    let fake = project();
    raise(&fake);

    let assert = fake.super_code(&["halt", "clear"]).assert().code(1);

    assert_eq!(
        stderr_of(assert.get_output()),
        "error: the halt was not cleared: only a person at a terminal can clear a halt; run this \
         command in a terminal\n"
    );
    assert!(fake.stdout_of(&["halt", "show"]).contains("config-broken"));
}

#[test]
fn a_bad_code_is_refused_by_the_command_line() {
    let fake = project();

    fake.super_code(&["halt", "raise", "Not A Code", "x"])
        .assert()
        .code(2);

    assert_eq!(fake.stdout_of(&["halt", "show", "--all"]), "");
}
