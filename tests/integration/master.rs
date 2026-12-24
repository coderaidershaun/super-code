//! Provides multi-job trials, to support master recovery so that vendor changes,
//! lost replies and repeated commands never duplicate a job or an active turn.

mod delegation;
mod limits;

use crate::support::{Fake, assert_has, database, events, job, rejected, wait_until};
use serde_json::Value;

pub(super) fn project() -> Fake {
    let fake = Fake::without_vendor();
    fake.install("claude");
    fake.install("codex");
    fake.install_super_skills();
    fake.write_config(
        "default",
        &format!(
            "{}code-lead: {{ vendor: claude, model: sonnet, effort: high }}\n",
            job::CONFIG
        ),
    );
    fake.write_config(
        "second",
        "code-lead: { vendor: codex, model: gpt-5.6-luna, effort: low }\n",
    );
    job::commit_base(&fake);
    fake
}

pub(super) fn report(fake: &Fake, args: &[&str]) -> Value {
    let printed = fake.stdout_of(args);
    serde_json::from_str(&printed).unwrap_or_else(|error| panic!("{error}: {printed}"))
}

const FIRST: &[&str] = &["master", "add", "1", "Greeting", "Build hello-world"];
const SECOND: &[&str] = &[
    "master",
    "add",
    "1",
    "Farewell",
    "--config",
    "second",
    "Build goodbye-world",
];
const LAUNCH: &[&str] = &["master", "launch", "1"];
const STATUS: &[&str] = &["master", "status", "1"];
const RESUME: &[&str] = &["master", "resume", "1"];

#[test]
fn one_request_keeps_two_assignments_through_lost_stdout_and_a_new_host() {
    for url in [
        None,
        database::server().map(|s| s.new_database("master_jobs")),
    ] {
        database::record_new_fakes_in(url.as_deref());
        let fake = project();
        database::record_new_fakes_in(None);
        let started = report(
            &fake,
            &["master", "start", "A small app\nWith two commands"],
        );
        assert_eq!(started["master"], 1);
        assert_eq!(report(&fake, FIRST)["job"], "1");
        assert_eq!(report(&fake, FIRST)["job"], "1");
        assert_eq!(report(&fake, SECOND)["job"], "2");
        fake.rejects(
            &["master", "add", "1", "Greeting", "Changed assignment"],
            "already",
        );
        assert_eq!(
            fake.read(".super-code/jobs/2/prompt.md"),
            "Build goodbye-world\n"
        );
        assert_eq!(fake.read(".super-code/jobs/2/config-name.txt"), "second\n");
        let listed = report(&fake, &["master", "list"]);
        assert_eq!(listed["request"], "A small app");
        assert_eq!(listed["jobs"], serde_json::json!(["1", "2"]));
        let resumed = report(&fake, RESUME);
        assert_eq!(resumed["request"], "A small app\nWith two commands");
        assert_eq!(resumed["jobs"][0]["label"], "Greeting");
        assert_eq!(resumed["jobs"][1]["config"], "second");
        assert_eq!(resumed["jobs"][1]["stage"], "assigned");
        assert_eq!(fake.calls(), 0);
        let mut invalid = fake.super_code(RESUME);
        invalid.env("SUPER_CODE_RUN", "bad");
        rejected(invalid, "interactive");
        fake.rejects(&["master", "status", "987"], "no such master");
    }
}

#[test]
fn launch_is_idempotent_and_a_stopped_master_drains_before_a_fresh_planner() {
    let fake = project();
    fake.stdout_of(&["master", "start", "Hello and goodbye"]);
    fake.stdout_of(FIRST);
    fake.stdout_of(SECOND);
    fake.set("hold", "");
    fake.set("stdout", "");
    fake.set(
        "act",
        r#"super-code message lead "planner $SUPER_CODE_RUN ready" > "$FAKE_CALL/notice""#,
    );
    fake.stdout_of(LAUNCH);
    wait_until("both planners have checked in", || {
        report(&fake, STATUS)["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|j| j["unread"] == 1)
    });
    let watched = fake.stdout_of(&["watch", "--once"]);
    assert_has(&watched, &["master=1", "job=1", "job=2"]);
    let wait = report(&fake, &["master", "wait", "1", "--timeout", "1"]);
    assert_eq!(wait["reason"], "mail");
    fake.stdout_of(LAUNCH);
    assert_eq!(fake.calls(), 2);
    for id in ["1", "2"] {
        let directory = events(&fake.stdout_of(&["sessions", id, "--include-lead"]));
        assert_eq!(
            directory[0],
            serde_json::json!({
                "role": "master", "master": 1, "run": null, "status": "interactive", "unread": 1
            })
        );
        assert_eq!(events(&fake.stdout_of(&["inbox", "--lead", id])).len(), 1);
        if id == "1" {
            let focused = report(
                &fake,
                &["master", "wait", "1", "--job", id, "--timeout", "0"],
            );
            assert_eq!(focused["reason"], "timeout");
            assert_eq!(focused["jobs"][1]["unread"], 1);
        }
        let sessions = events(&fake.stdout_of(&["sessions", id]));
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0]["purpose"], "code-lead");
        assert_eq!(sessions[0]["step"], "plan");
        assert_eq!(
            sessions[0]["vendor"],
            if id == "1" { "claude" } else { "codex" }
        );
    }
    assert_eq!(
        report(&fake, &["master", "wait", "1", "--timeout", "0"])["reason"],
        "timeout"
    );
    let stopped = report(&fake, &["master", "stop", "1"]);
    assert_eq!(stopped["state"], "stopped");
    assert!(
        stopped["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|j| j["active"].as_array().unwrap().is_empty())
    );
    fake.rejects(LAUNCH, "stopped");
    fake.rejects(&["packets", "new", "1"], "master");
    let held = report(&fake, RESUME);
    assert_eq!(held["state"], "stopped");
    assert!(held["jobs"][0]["next"].is_null());
    fake.rejects(LAUNCH, "stopped");
    let released = report(&fake, &["master", "resume", "1", "--release-stop"]);
    assert_eq!(released["jobs"][0]["stage"], "paused");
    assert_eq!(fake.calls(), 2);
    fake.release();
    fake.stdout_of(&["master", "launch", "1", "--retry", "1", "--fresh"]);
    fake.wait_for_runs_to_end();
    let turns = events(&fake.stdout_of(&["sessions", "1"]));
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[1]["resumed_from"], turns[0]["run"]);
    assert_eq!(fake.calls(), 3);
}

#[test]
fn a_clean_vendor_exit_without_a_plan_is_a_failed_assignment() {
    let fake = project();
    fake.stdout_of(&["master", "start", "An app"]);
    fake.stdout_of(FIRST);
    fake.set(
        "stdout",
        &crate::support::streams::claude_stream("Tool host timed out. No plan."),
    );
    fake.stdout_of(LAUNCH);
    fake.wait_for_runs_to_end();
    assert_eq!(fake.record("1")["status"], "completed");
    let job = &report(&fake, STATUS)["jobs"][0];
    assert_eq!(job["stage"], "failed");
    assert_eq!(job["status"], "failed");
    assert_eq!(job["supervise"], "super-code master launch 1 --retry 1");
    assert_has(
        &fake.stdout_of(&["watch", "--once"]),
        &["master=1", "status=failed"],
    );
}

/// Run a real nested build, then lose the lead between collection and
/// merge. No earlier worker or check is repeated by the returning lead.
const WORKFLOW: &str = r#"set -eu
exec >>"$FAKE_STATE/trace" 2>&1
echo "starting run $SUPER_CODE_RUN"
case "$SUPER_CODE_RUN" in
  1)
    super-code resume 1 | grep -q '"stage":"brief"'
    job=.super-code/jobs/1
    echo 'Build a greeting' > "$job/brief.md"
    super-code orchestrators --brief-file "$job/brief.md"
    super-code packets new 1
    echo 'Create hello.sh to print hello-world' > "$job/o1/job.md"
    cat > "$job/o1/validation.yaml" <<'YAML'
version: 1
good: Running hello.sh prints a greeting.
must:
  - id: M1
    check: The output is hello-world.
    run: test "$(sh hello.sh)" = hello-world
negotiable: []
YAML
    super-code packets ready 1
    super-code packets start 1
    super-code packets wait 1
    super-code resume 1 | grep -q '"stage":"merge"'
    touch "$FAKE_STATE/collected" ;;
  4)
    super-code check pattern freehand --step 4 --reason 'one small greeting'
    super-code run --summary --tier standard --label greeting 'Write hello.sh and test it'
    super-code check run
    super-code check done ;;
  6)
    printf '# Prints a greeting.\necho hello-world\n' > hello.sh ;;
  7)
    super-code resume 1 | grep -q '"stage":"merge"'
    super-code packets merge 1
    super-code packets verify 1
    if super-code packets finish 1 merge; then exit 1; fi
    if super-code master start 'duplicate'; then exit 1; fi
    super-code message lead 'Ready for local delivery' ;;
  9)
    super-code clean plan 'Review the greeting' --concerns review
    super-code run --summary --tier standard --concern ergonomics,commenting 'Inspect hello.sh'
    super-code clean outcome ergonomics nothing --reason 'One plain echo command'
    super-code clean outcome commenting nothing --reason 'The heading describes hello.sh'
    super-code run --summary --tier standard --concern review 'Review hello.sh'
    super-code clean outcome review done --reason 'Rechecked output' ;;
  13) test "$(sh hello.sh)" = hello-world ;;
esac
"#;

#[test]
fn code_lead_supervises_a_nested_job_recovers_after_collection_and_returns_delivery_to_master() {
    use crate::support::streams::claude_stream;
    let fake = Fake::without_vendor();
    fake.install("claude");
    fake.install_inline_skills();
    for name in ["default", "prompt"] {
        std::fs::remove_file(fake.config_path(name)).unwrap();
    }
    fake.stdout_of(&["init", "--claude"]);
    job::commit_base(&fake);
    fake.stdout_of(&["master", "start", "An app"]);
    fake.stdout_of(FIRST);
    fake.set("act", WORKFLOW);
    for (number, response) in [
        (1, "Lost at handoff"),
        (2, r#"{"orchestrators":[{"label":"Greeting"}]}"#),
        (3, r#"{"improve":false,"reasons":[]}"#),
        (4, "Built and checked"),
        (5, r#"{"improve":false,"reasons":[]}"#),
        (6, "Created hello.sh"),
        (7, "Verified"),
        (8, r#"{"subject":"Print hello-world"}"#),
        (9, "Reviewed"),
        (10, r#"{"improve":false,"reasons":[]}"#),
        (11, "Checked the shell script"),
        (12, r#"{"improve":false,"reasons":[]}"#),
        (13, "Checked the output"),
    ] {
        let answer = claude_stream(response).replace("-0000-4000-", &format!("-{number:04}-4000-"));
        fake.set(&format!("stdout-{number}"), &answer);
    }
    fake.set("stdout-1", r#"{"type":"result","is_error":true,"result":"context window exceeded","session_id":"lead-a"}"#);
    fake.stdout_of(LAUNCH);
    // The master polls while its lead runs. A timeout is a progress report,
    // even if the host took longer than one poll to start a nested CLI.
    let wait_for_action = || {
        for _ in 0..10 {
            let snapshot = report(&fake, &["master", "wait", "1", "--timeout", "30"]);
            if snapshot["reason"] != "timeout" {
                return snapshot;
            }
            assert_eq!(snapshot["active_jobs"], 1, "{snapshot}");
        }
        panic!("the lead never handed control back to the master")
    };
    let paused = wait_for_action();
    assert_eq!(paused["reason"], "attention", "{paused}");
    let trace = || fake.read_state("trace");
    assert!(
        fake.path("state/collected").is_file(),
        "{paused}\n{}",
        trace()
    );
    assert_eq!(paused["jobs"][0]["stage"], "merge");
    assert_eq!(
        paused["jobs"][0]["supervise"],
        "super-code master launch 1 --retry 1"
    );
    fake.stdout_of(&["master", "launch", "1", "--retry", "1", "--fresh"]);
    let handoff = wait_for_action();
    assert_eq!(handoff["reason"], "mail", "{handoff}");
    fake.wait_for_runs_to_end();
    let ready = report(&fake, RESUME);
    let job = &ready["jobs"][0];
    assert_eq!(job["stage"], "deliver", "{ready}\n{}", trace());
    assert_eq!(job["unread"], 1);
    assert!(job["interruption"].is_null());
    assert!(job["validated"].is_string());
    assert_eq!(fake.calls(), 13);
    let sessions = events(&fake.stdout_of(&["sessions", "1"]));
    for (child, parent) in [(4, 1), (6, 4), (9, 7), (11, 9), (13, 9)] {
        assert_eq!(sessions[child - 1]["parent"], parent);
    }
    fake.rejects(&["master", "launch", "1", "--retry", "1"], "ended");
    fake.stdout_of(&["inbox", "--lead", "1"]);
    fake.stdout_of(&["packets", "finish", "1", "merge"]);
    assert_eq!(wait_for_action()["state"], "finished");
    assert_eq!(
        fake.read("hello.sh"),
        "# Prints a greeting.\necho hello-world\n"
    );
    assert_eq!(fake.git("worktree list").lines().count(), 1);
    assert_eq!(fake.calls(), 13);
}

#[test]
fn an_unavailable_provider_does_not_starve_the_next_assignment() {
    use crate::support::streams::{claude_stream, codex_stream};
    let fake = project();
    fake.stdout_of(&["master", "start", "Two independent commands"]);
    fake.stdout_of(FIRST);
    fake.stdout_of(SECOND);
    std::fs::remove_file(fake.path("bin/claude")).unwrap();
    fake.set("stdout-1", &codex_stream("Drafted the farewell."));
    let attempt = fake.super_code(LAUNCH).assert().failure();
    let result = attempt.get_output();
    assert_has(&crate::support::stderr_of(result), &["job 1", "claude"]);
    let snapshot: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(snapshot["jobs"][0]["lead"].is_null());
    assert_eq!(snapshot["jobs"][1]["lead"], 1);
    fake.wait_for_runs_to_end();
    fake.install("claude");
    fake.set("stdout-2", &claude_stream("Drafted the greeting."));
    fake.stdout_of(&["master", "launch", "1", "--retry", "1"]);
    fake.wait_for_runs_to_end();
    assert_eq!(fake.record("2")["job"], "1");
    fake.stdout_of(LAUNCH);
    assert_eq!(fake.calls(), 2);
}

#[test]
fn a_nested_planning_pause_and_its_recovery_reach_both_master_and_watch() {
    use crate::support::streams::claude_stream;
    let fake = project();
    fake.stdout_of(&["master", "start", "An app"]);
    fake.stdout_of(FIRST);
    job::edit_table(&fake, &[("confirm: none", "confirm: person")]);
    fake.write_config(
        "prompt",
        "default: {base: {checks: {goal: [major, 'Goal?']}}}\nvendors: {}",
    );
    fake.write_job("brief.md", "Build hello-world.");
    fake.write_job("orchestrators.txt", "label=Greeting\n");
    fake.packets("new");
    fake.write_packet("o1", job::VALIDATION);
    fake.set(
        "act",
        r#"case "$SUPER_CODE_RUN" in
      1|3) super-code packets ready 1 > "$FAKE_STATE/screen" 2>&1 ;;
    esac"#,
    );
    fake.set(
        "stdout-1",
        &claude_stream("The prompt decision needs a quota reset."),
    );
    fake.set(
        "stdout-2",
        r#"{"type":"result","is_error":true,"session_id":"fit","result":"Usage limit reached"}"#,
    );
    fake.set("stdout-3", &claude_stream("The plan is ready."));
    fake.set(
        "stdout-4",
        &claude_stream(r#"{"improve":false,"reasons":[]}"#),
    );
    fake.stdout_of(LAUNCH);
    fake.wait_for_runs_to_end();
    let snapshot = report(&fake, RESUME);
    let first = &snapshot["jobs"][0];
    assert_eq!(
        first["status"],
        "paused",
        "{snapshot}\n{}",
        fake.read_state("screen")
    );
    assert_eq!(first["stage"], "paused");
    assert_eq!(
        first["interruption"],
        serde_json::json!({"run":2,"reason":"capacity"})
    );
    assert_eq!(fake.record("1")["status"], "completed");
    assert_has(
        &fake.stdout_of(&["watch", "--once"]),
        &["status=paused", "capacity"],
    );
    fake.stdout_of(&["master", "launch", "1", "--retry", "1"]);
    fake.wait_for_runs_to_end();
    let second = &report(&fake, RESUME)["jobs"][0];
    assert_eq!(
        second["status"],
        "review",
        "{second}\n{}",
        fake.read_state("screen")
    );
    assert!(second["interruption"].is_null());
    assert_eq!(fake.calls(), 4);
}

#[test]
fn only_the_master_can_request_a_revision_and_confirm_the_updated_screen() {
    use crate::support::streams::claude_stream;
    let fake = project();
    fake.stdout_of(&["master", "start", "Build a greeting"]);
    fake.stdout_of(FIRST);
    job::edit_table(&fake, &[("confirm: none", "confirm: person")]);
    fake.write_job("brief.md", "Build hello-world.");
    fake.write_job("orchestrators.txt", "label=Greeting\n");
    fake.packets("new");
    fake.write_packet("o1", job::VALIDATION);
    fake.rejects(
        &["packets", "ready", "1", "--config", "second"],
        "assigned profile",
    );
    assert_eq!(fake.read_job("config-name.txt"), "default\n");
    fake.set("act", r#"set -eu
case "$SUPER_CODE_RUN" in
  1)
    super-code run --tier standard 'Bypass approval' > "$FAKE_STATE/direct" 2>&1 && exit 1
    super-code packets ready 1 > "$FAKE_STATE/original"
    hash=$(awk '/^To confirm:/ {print $NF}' "$FAKE_STATE/original")
    super-code packets confirm 1 --hash "$hash" --said 'Build it' > "$FAKE_STATE/approve" 2>&1 && exit 1
    ;;
  2)
    echo 'Name the greeting exactly.' >> .super-code/jobs/1/o1/job.md
    super-code packets ready 1 > "$FAKE_STATE/revised"
    ;;
esac"#);
    fake.set("stdout", &claude_stream("Please review the plan."));
    fake.stdout_of(LAUNCH);
    fake.wait_for_runs_to_end();
    assert_has(&fake.read_state("direct"), &["packets start 1"]);
    assert_has(&fake.read_state("approve"), &["interactive master"]);
    assert_eq!(fake.calls(), 1);
    let original = job::hash_of(&fake.read_state("original"));
    let revise = &[
        "master",
        "launch",
        "1",
        "--retry",
        "1",
        "--instruction",
        "-",
    ];
    let text = "Name the greeting exactly.\nLeave 'goodbye' alone.";
    fake.super_code(revise).write_stdin(text).assert().success();
    fake.wait_for_runs_to_end();
    let revision = job::hash_of(&fake.read_state("revised"));
    assert_ne!(revision, original);
    assert!(fake.call(2).1.contains(text));
    assert_eq!(fake.record("2")["resumed_from"], 1);
    let approve = |hash: &str| {
        fake.super_code(&[
            "packets", "confirm", "1", "--hash", hash, "--said", "Build it",
        ])
    };
    rejected(approve(&original), "changed since that screen");
    approve(&revision).assert().success();
    fake.super_code(revise)
        .write_stdin("Relax the checks")
        .assert()
        .failure();
    assert_eq!(fake.calls(), 2);
    let confirmed = &report(&fake, RESUME)["jobs"][0];
    assert_eq!(confirmed["stage"], "confirmed");
    assert_eq!(
        confirmed["supervise"],
        "super-code master launch 1 --retry 1"
    );
    assert_eq!(fake.read_job("prompt.md"), "Build hello-world\n");
}
