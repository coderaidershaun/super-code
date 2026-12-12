//! Provides end-to-end tests of routing and prompt checks, to support safe
//! delegation so that a changed profile or an untracked worker cannot go unnoticed.

use std::fs;

use crate::support::job::{
    CONFIG, VALIDATION, as_orchestrator, commit_base, edit_table, finish, hash_of, packets_of,
    started, written,
};

#[test]
fn fitting_follows_the_receiver_profile_and_notes_and_recovers_from_edited_output() {
    let fake = written(VALIDATION);
    let ready = || fake.stdout_of(&["packets", "ready", "1"]);
    let notes = "default:\n  base:\n    checks: {goal: [major, 'Goal?']}\nvendors: {}\n";
    fake.write_config("prompt", notes);
    let folder = fs::File::open(fake.project_file(".super-code/jobs/1")).unwrap();
    folder.try_lock().unwrap();
    for command in [
        &["packets", "ready", "1"][..],
        &[
            "packets", "confirm", "1", "--hash", "abcd1234", "--said", "go ahead",
        ],
    ] {
        let locked = fake.refused(command, 1);
        assert!(locked.contains("cannot lock the job folder"), "{locked}");
    }
    drop(folder);
    let before = ready();
    let calls = fake.calls();
    assert_eq!(calls, 2, "one check per packet");
    assert_eq!(before, ready());
    assert_eq!(fake.calls(), calls);

    let config = CONFIG.replacen("model: sonnet", "model: opus", 1);
    fake.write_config("default", &config);
    let after = ready();
    assert_ne!(hash_of(&before), hash_of(&after));
    assert_eq!(fake.calls(), calls + 2);
    fake.write_config("prompt", &notes.replace("Goal?", "Missing goal?"));
    assert_ne!(hash_of(&after), hash_of(&ready()));
    assert_eq!(fake.calls(), calls + 4);

    let path = fake.project_file(".super-code/jobs/1/o1/fitted.md");
    fs::write(&path, "unreviewed instructions").expect("edit");
    ready();
    assert_eq!(fake.calls(), calls + 5, "only recheck the affected packet");
    assert_eq!(
        fs::read_to_string(path).expect("refit"),
        "Write out.txt with the word hello.\n"
    );
    let new_checker = config.replace(
        "system-1: { vendor: claude, model: haiku",
        "system-1: { vendor: claude, model: sonnet",
    );
    fake.write_config("default", &new_checker);
    let checked = ready();
    assert_eq!(fake.calls(), calls + 7);
    fake.write_config("other", &new_checker);
    let profile = fake.stdout_of(&["packets", "ready", "1", "--config", "other"]);
    assert_ne!(hash_of(&checked), hash_of(&profile));
    assert_eq!(fake.calls(), calls + 9);
    fs::write(
        fake.project_file(".super-code/jobs/1/brief.md"),
        "Changed scope.",
    )
    .expect("brief");
    assert_ne!(hash_of(&ready()), hash_of(&checked));
}

#[test]
fn missing_skills_on_secondary_routes_are_caught_before_the_first_model_call() {
    let fake = written(VALIDATION);
    fake.install_super_skills();
    for purpose in [
        "tier-challenger",
        "git-commit",
        "prompt-improve",
        "system-1",
    ] {
        let route = format!(
            "{purpose}: {{ vendor: claude, model: haiku, effort: medium, skills: [missing-skill] }}"
        );
        let routes: Vec<_> = CONFIG
            .lines()
            .filter(|line| !line.starts_with(purpose))
            .chain([route.as_str()])
            .collect();
        fake.write_config("default", &routes.join("\n"));
        let refused = fake.refused(&["packets", "ready", "1"], 1);
        assert!(refused.contains("missing-skill"), "{purpose}: {refused}");
        assert_eq!(fake.calls(), 0);
    }
}

#[test]
fn the_commit_route_is_visible_only_when_a_skill_enables_it() {
    let fake = written(VALIDATION);
    let ready = || fake.stdout_of(&["packets", "ready", "1"]);
    let fallback = "Commit subject: generated locally.";
    assert!(ready().contains(fallback));
    fake.install_super_skills();
    let config = format!(
        "{CONFIG}git-commit: {{ vendor: claude, model: haiku, effort: medium, skills: [] }}\n"
    );
    fake.write_config("default", &config);
    assert!(ready().contains(fallback));
    fake.write_config("default", &config.replace("[]", "[git-commit]"));
    let screen = ready();
    assert!(screen.contains("Commit subject: claude/haiku/medium [git-commit]."));
    assert!(!screen.contains(fallback));
}

#[test]
fn verification_reports_native_delegation_by_an_antigravity_worker() {
    let (fake, packets) = started(VALIDATION, &[]);
    fake.install("agy");
    fake.set("stdout", concat!(
        r#"{"event":"step_update","step_update":{"step_index":1,"step_type":"subagent","state":"DONE","subagent_info":{"subagents":[{"role":"reader"}]}}}"#, "\n",
        r#"{"event":"result","result":{"status":"SUCCESS","response":"read"}}"#, "\n"
    ));
    as_orchestrator(
        &fake,
        "o1",
        packets[0].0,
        &[
            "run",
            "--tier",
            "standard",
            "--vendor",
            "agy",
            "--model",
            "gemini-4-hydrogen",
            "--role",
            "reader",
            "List the files",
        ],
    )
    .assert()
    .success();
    // A job run outside a packet (for example, a review agent) must also
    // appear in the final report, even with only summary events on stdout.
    fake.super_code(&[
        "run",
        "--tier",
        "standard",
        "--summary",
        "--vendor",
        "agy",
        "--model",
        "gemini-4-hydrogen",
        "--role",
        "critic",
        "Review the files.",
    ])
    .env("SUPER_CODE_JOB", "1")
    .assert()
    .success();
    fake.set("stdout", &crate::support::streams::claude_stream("done"));
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    fake.stdout_of(&["packets", "merge", "1"]);
    let report = fake.stdout_of(&["packets", "verify", "1"]);
    assert!(
        report.contains("(o1 tier-standard) used its own sub-agent tool once")
            && report.contains("(job tier-standard) used its own sub-agent tool once"),
        "{report}"
    );
}

#[test]
fn blocking_one_packet_does_not_announce_a_job_wide_stop() {
    let fake = written(VALIDATION);
    let before = fake.stdout_of(&["packets", "ready", "1"]);
    edit_table(&fake, &[("on_block: request", "on_block: packet")]);
    let screen = fake.stdout_of(&["packets", "ready", "1"]);
    assert_ne!(hash_of(&before), hash_of(&screen));
    assert!(screen.contains("stops only its packet."));
    commit_base(&fake);
    let packets = packets_of(&fake.stdout_of(&["packets", "start", "1"]));
    fake.wait_for_runs_to_end();
    let output = as_orchestrator(
        &fake,
        "o1",
        packets[0].0,
        &["check", "block", "M1", "--reason", "missing tool"],
    )
    .output()
    .expect("block");
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("Only this packet stops."));
    finish(&fake, "o2", &packets[1], "hello\n");
    let waited = fake.stdout_of(&["packets", "wait", "1", "--timeout", "5"]);
    assert!(waited.contains("o1 status=blocked"), "{waited}");
    assert!(
        waited.contains("o2 status=done_with_shortfalls"),
        "{waited}"
    );
    assert!(!waited.contains("Request 1 stopped"), "{waited}");
}
