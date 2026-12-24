//! Provides direct delegation trials, to support independent review so that
//! a master or lead can gather evidence without creating another assignment.

use super::{FIRST, LAUNCH, STATUS, project, report};
use crate::support::{assert_has, database, events, streams::claude_stream, wait_until};

#[test]
fn standalone_helpers_need_no_assignment_and_keep_their_scope_on_resume() {
    let fake = project();
    fake.write("CODEBASE.md", "Keep this outline.");
    fake.write("parser.rs", "// Example");
    fake.set("stdout", &claude_stream("Reviewed."));
    fake.set(
        "act",
        r#"
test "$SUPER_CODE_RUN" -le 2 || exit 1
super-code run --tier small nested > "$FAKE_STATE/nested" 2>&1
super-code master start duplicate > "$FAKE_STATE/control" 2>&1
super-code codebase --for-human > "$FAKE_STATE/write-tree" 2>&1
super-code codebase --only rust > "$FAKE_STATE/tree"
"#,
    );
    let result = fake.stdout_of(&[
        "run",
        "--helper",
        "--tier",
        "standard",
        "--summary",
        "--label",
        "Inventory",
        "Inspect the tree",
    ]);
    assert_eq!(events(&result).last().unwrap()["status"], "completed");
    let first = fake.record("1");
    assert_eq!(first["step"], "helper");
    assert_eq!(first["purpose"], "tier-standard");
    assert!(first["job"].is_null() && first["packet"].is_null() && first["parent"].is_null());
    assert_has(&fake.stdin(), &["read-only", "Inspect the tree"]);
    fake.stdout_of(&["run", "--resume", "1", "--summary", "Check again"]);
    assert_eq!(fake.record("2")["step"], "helper");
    assert_eq!(fake.record("2")["resumed_from"], 1);
    assert_has(&fake.read_state("nested"), &["helper"]);
    assert_has(&fake.read_state("control"), &["helper"]);
    assert_has(&fake.read_state("write-tree"), &["helper", "--for-human"]);
    assert_has(&fake.read_state("tree"), &["parser.rs"]);
    assert_eq!(fake.read("CODEBASE.md"), "Keep this outline.");
    assert_eq!(fake.calls(), 2);
    assert!(fake.stdout_of(&["master", "list"]).is_empty());
    for arguments in [
        &["--purpose", "code-lead"][..],
        &["--tier", "small", "--step", "plan"],
        &["--tier", "small", "--packet-owner", "0"],
        &["--tier", "small", "--checkpoint-after", "0"],
        &["--resume", "1"],
    ] {
        let mut args = vec!["run", "--helper"];
        args.extend(arguments);
        fake.super_code(&args).assert().code(2);
    }
}

#[test]
fn a_lead_can_consult_two_helpers_in_one_slot_and_a_stop_drains_all_three() {
    let fake = project();
    fake.stdout_of(&["master", "start", "Build an app"]);
    fake.stdout_of(FIRST);
    fake.set(
        "stdout",
        &claude_stream(r#"{"improve":false,"reasons":[]}"#),
    );
    fake.set(
        "act",
        r#"
if [ "$SUPER_CODE_RUN" = 1 ]; then
    super-code run --helper --tier standard --label first --summary 'Inspect tests' &
    super-code run --helper --tier strong --label second --summary 'Inspect code' &
    wait
elif [ -n "$SUPER_CODE_HELPER" ]; then
    super-code packets start 1 > "$FAKE_CALL/control" 2>&1
    while test -d "$FAKE_STATE"; do sleep 0.1; done
fi
"#,
    );
    fake.stdout_of(LAUNCH);
    wait_until("two helpers start", || {
        fake.path("state/call-2/control").is_file() && fake.path("state/call-3/control").is_file()
            || report(&fake, STATUS)["active_jobs"] == 0
    });
    let snapshot = report(&fake, STATUS);
    assert_eq!(snapshot["job_limit"], 3);
    assert_eq!(snapshot["active_jobs"], 1);
    assert_eq!(snapshot["jobs"][0]["active"].as_array().unwrap().len(), 3);
    assert_eq!(snapshot["jobs"][0]["lead"], 1);
    let sessions = events(&fake.stdout_of(&["sessions", "1"]));
    let helpers: Vec<_> = sessions.iter().filter(|r| r["step"] == "helper").collect();
    assert_eq!(helpers.len(), 2, "{sessions:?}");
    for helper in helpers {
        assert_eq!(helper["parent"], 1);
        assert!(helper["packet"].is_null());
        let run = helper["run"].to_string();
        assert_eq!(fake.record(&run)["config"], "default");
    }
    let stopped = report(&fake, &["master", "stop", "1"]);
    assert_eq!(stopped["state"], "stopped");
    assert_eq!(stopped["active_jobs"], 0);
    assert_eq!(fake.calls(), 3);
    for call in 2..=3 {
        assert_has(
            &fake.read_state(&format!("call-{call}/control")),
            &["helper"],
        );
    }
}

#[test]
fn the_lead_can_resume_its_helper_but_cannot_relabel_another_assignment() {
    let fake = project();
    fake.stdout_of(&["master", "start", "Review the parser"]);
    fake.stdout_of(FIRST);
    fake.set("stdout", &claude_stream("See parser.rs line 3."));
    fake.set("act", r#"
if [ "$SUPER_CODE_RUN" = 1 ]; then
    super-code run --helper --tier small --write --cwd .. 'Unreviewed edit' > "$FAKE_STATE/write" 2>&1
    super-code run --helper --tier small --config second 'Wrong profile' > "$FAKE_STATE/profile" 2>&1
    super-code run --helper --tier small --summary 'Review parser' > "$FAKE_STATE/review"
    super-code run --resume 2 --summary 'Verify parser' > "$FAKE_STATE/verify"
    super-code run --resume 3 --packet-owner 0 'Reassign' > "$FAKE_STATE/owner" 2>&1
fi
"#);
    fake.stdout_of(LAUNCH);
    fake.wait_for_runs_to_end();
    assert_has(&fake.read_state("write"), &["standalone"]);
    assert_has(&fake.read_state("profile"), &["assigned config"]);
    assert_has(&fake.read_state("owner"), &["packet owner"]);
    assert_eq!(fake.calls(), 3);
    let resumed = fake.record("3");
    assert_eq!(resumed["step"], "helper");
    assert_eq!(resumed["resumed_from"], 2);
    assert_eq!(resumed["parent"], 1);
    assert_eq!(resumed["job"], "1");
    fake.rejects(&["run", "--resume", "3", "Continue"], "active code-lead");
}

#[test]
fn a_standalone_writer_needs_an_exclusive_workspace() {
    let fake = project();
    let path = fake.path("isolated");
    std::fs::create_dir(&path).unwrap();
    fake.rejects(&write("."), "separate workspace");
    fake.super_code(&["run", "--helper", "--tier", "small", "--write", "Draft"])
        .assert()
        .code(2);
    fake.super_code(&["run", "--tier", "small", "--write", "--cwd", ".", "Draft"])
        .assert()
        .code(2);
    let target = path.to_str().unwrap();
    let mut reader = write(target).to_vec();
    reader.extend(["--role", "reader"]);
    fake.rejects(&reader, "reader");
    let lock = std::fs::File::open(&path).unwrap();
    lock.try_lock().unwrap();
    fake.rejects(&write(target), "busy");
    assert!(
        crate::support::test_git()
            .args(["init", "-q"])
            .current_dir(&path)
            .status()
            .unwrap()
            .success()
    );
    let subdirectory = path.join("part");
    std::fs::create_dir(&subdirectory).unwrap();
    fake.rejects(&write(subdirectory.to_str().unwrap()), "busy");
    drop(lock);
    fake.set("stdout", &claude_stream("Created a draft."));
    fake.set("act", "echo review > draft.txt");
    fake.stdout_of(&write(target));
    assert_eq!(fake.record("1")["step"], "helper-write");
    fake.rejects(
        &["run", "--resume", "1", "--role", "reader", "Review"],
        "reader",
    );
    assert_eq!(
        std::fs::read_to_string(path.join("draft.txt")).unwrap(),
        "review\n"
    );
    fake.rejects(
        &["run", "--resume", "1", "--fresh", "--cwd", ".", "Continue"],
        "original checkout",
    );
}

#[test]
fn an_explicit_directory_alone_keeps_a_reader_read_only() {
    let fake = project();
    fake.set("stdout", &claude_stream("Reviewed."));
    fake.stdout_of(&[
        "run", "--helper", "--tier", "small", "--role", "reader", "--cwd", ".", "Inspect",
    ]);
    fake.stdout_of(&["run", "--resume", "1", "Review again"]);
    for id in ["1", "2"] {
        let run = fake.record(id);
        assert_eq!(run["step"], "helper");
        assert_eq!(run["role"], "reader");
        assert_has(run["prompt"].as_str().unwrap(), &["reader", "read-only"]);
    }
}

fn projects(database_name: &str) -> impl Iterator<Item = super::Fake> {
    let postgres = database::server().map(|server| server.new_database(database_name));
    std::iter::once(None).chain(postgres.map(Some)).map(|url| {
        database::record_new_fakes_in(url.as_deref());
        let fake = project();
        database::record_new_fakes_in(None);
        fake
    })
}

fn write(cwd: &str) -> [&str; 8] {
    [
        "run", "--helper", "--tier", "small", "--write", "--cwd", cwd, "Draft",
    ]
}

fn ordinary(cwd: &str) -> [&str; 6] {
    ["run", "--tier", "small", "--cwd", cwd, "Draft"]
}

fn held_writer(fake: &super::Fake, args: &[&str]) -> std::process::Child {
    std::fs::create_dir_all(fake.path("external/part")).unwrap();
    fake.set("stdout", &claude_stream("Drafted."));
    fake.set(
        "act",
        r#"if test "$SUPER_CODE_RUN" = 1; then
            while test -f "$FAKE_STATE/hold-writer"; do sleep 0.1; done
        fi"#,
    );
    fake.set("hold-writer", "");
    let mut first = fake.spawn_super_code(args);
    wait_until("first writer starts", || {
        fake.calls() == 1 || first.try_wait().unwrap().is_some()
    });
    assert_eq!(fake.calls(), 1);
    first
}

#[test]
fn ordinary_runs_can_share_work_but_exclude_a_writing_helper() {
    for fake in projects("helper_mixed") {
        let mut worker = held_writer(&fake, &ordinary("../external"));
        fake.stdout_of(&ordinary("../external"));
        fake.rejects(&write("../external/part"), "busy");
        worker.kill().unwrap();
        worker.wait().unwrap();
        fake.rejects(&write("../external/part"), "busy");
        assert_eq!(fake.calls(), 2);
        retry_after_exit(&fake, &write("../external/part"));
        assert_eq!(fake.calls(), 3);
    }
}

// Retry admission directly. Polling watch here would reap the stale record
// and hide a writer that never releases its workspace on its own.
fn retry_after_exit(fake: &super::Fake, args: &[&str]) {
    std::fs::remove_file(fake.path("state/hold-writer")).unwrap();
    wait_until("writer can enter after orphan exits", || {
        let output = fake.command(args).output().unwrap();
        if output.status.success() {
            return true;
        }
        assert_has(&String::from_utf8_lossy(&output.stderr), &["busy"]);
        false
    });
}

#[test]
fn a_live_or_orphaned_writer_reserves_its_entire_workspace() {
    for fake in projects("helper_writer") {
        let mut first = held_writer(&fake, &write("../external/part"));
        fake.rejects(&write("../external"), "busy");
        fake.rejects(&ordinary("../external"), "busy");
        first.kill().unwrap();
        first.wait().unwrap();
        assert_has(&fake.stdout_of(&["watch", "--once"]), &["status=orphaned"]);
        fake.rejects(&write("../external/part"), "busy");
        fake.rejects(&write("../external"), "busy");
        fake.rejects(&ordinary("../external"), "busy");
        assert_eq!(fake.calls(), 1);
        retry_after_exit(&fake, &ordinary("../external"));
        assert_eq!(fake.calls(), 2);
    }
}

#[test]
fn simultaneous_parent_and_child_writers_admit_exactly_one() {
    for fake in projects("helper_race") {
        std::fs::create_dir_all(fake.path("external/part")).unwrap();
        fake.set("stdout", &claude_stream("Drafted."));
        fake.set("hold", "");
        fake.set(
            "act",
            r#"while test -f "$FAKE_STATE/hold"; do sleep 0.1; done"#,
        );
        let mut parent = fake.spawn_super_code(&write("../external"));
        let mut child = fake.spawn_super_code(&write("../external/part"));
        wait_until("one writer refused", || {
            parent.try_wait().unwrap().is_some()
                || child.try_wait().unwrap().is_some()
                || fake.calls() == 2
        });
        std::fs::remove_file(fake.path("state/hold")).unwrap();
        assert_ne!(
            parent.wait().unwrap().success(),
            child.wait().unwrap().success()
        );
        assert_eq!(fake.calls(), 1);
    }
}

#[test]
fn a_lead_that_finishes_during_setup_cannot_register_a_new_helper() {
    use super_code::store::{NewRun, Store, place};

    for fake in projects("helper_parent") {
        fake.stdout_of(&["master", "start", "Build an app"]);
        fake.stdout_of(FIRST);
        fake.set("stdout", &claude_stream("Review complete."));
        fake.stdout_of(LAUNCH);
        fake.wait_for_runs_to_end();
        let folder = fake.project_file(".super-code");
        let store =
            Store::open(place::locate(&folder, None, Some(&fake.path("store"))).unwrap()).unwrap();
        assert_eq!(store.run(Some(1)).unwrap().status, "completed");
        // Model the final admission after the command checked the live lead.
        let error = store
            .start_run(&NewRun {
                purpose: "tier-standard",
                label: None,
                config: "default",
                config_file: "config-default.yaml",
                overridden: None,
                skills: &[],
                skills_version: None,
                vendor: "claude",
                model: "sonnet",
                effort: "high",
                inexact: None,
                prompt: "Review",
                cwd: fake.work().to_str().unwrap(),
                command: &[],
                session: None,
                resumed_from: None,
                parent: Some(1),
                step: Some("helper"),
                skills_from: "config",
                role: None,
                why: None,
                job: Some("1"),
                packet: None,
            })
            .unwrap_err();
        assert_has(&error.to_string(), &["ended before helper registration"]);
        assert_eq!(store.sessions("1").unwrap().len(), 1);
    }
}
