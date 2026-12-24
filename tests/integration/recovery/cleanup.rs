//! Provides interrupted cleanup trials, to support reliable delivery
//! so that recovery preserves edits and rechecks the confirmed validation.

use std::fs;

use super::{QUOTA, VALIDATION, assert_has, report};

#[test]
fn cleanup_keeps_an_interrupted_checkout_and_resumes_before_delivery() {
    let fake = crate::support::job::merged(VALIDATION, &[]);
    fake.set(
        "act",
        r#"case "$(cat)" in
        *"You are the clean-up orchestrator"*)
            echo progress > notes
            cp "$FAKE_STATE/quota" "$FAKE_STATE/stdout-${FAKE_CALL##*-}" ;;
    esac"#,
    );
    fake.set("quota", QUOTA);
    let error = fake.refused(&["packets", "verify", "1"], 1);
    assert_has(&error, &["capacity", "super-code clean 1"]);
    fake.rejects(&["packets", "remove", "1"], "super-code clean 1");
    let last = fake.calls();
    fake.rejects(
        &["run", "--resume", &last.to_string(), "bypass"],
        "super-code clean 1",
    );
    assert_eq!(fake.calls(), last);
    assert_eq!(
        fs::read_to_string(fake.path("work-super-code/1/merged/notes")).unwrap(),
        "progress\n"
    );
    // On re-entry a vendor can reject its old session. Another explicit
    // attempt must be able to start fresh without dropping the edit.
    fake.set("act", "true");
    fake.set(
        &format!("stdout-{}", last + 1),
        r#"{"type":"result","is_error":true,"result":"Session not found."}"#,
    );
    fake.rejects(&["clean", "1"], "super-code clean 1");
    assert!(fake.call(last + 1).0.iter().any(|a| a == "--resume"));
    assert_has(
        &fake.stdout_of(&["watch", "--once"]),
        &["job=1 status=paused", "interruption=session_expired"],
    );
    assert_eq!(
        report(&fake, &["resume", "1"])["next"],
        "super-code clean 1"
    );
    let last = last + 1;
    fake.set(
        "act",
        r#"cat notes > "$FAKE_STATE/continued"
cat notes >> out.txt
rm notes
super-code clean keep --concern ergonomics --message "Add notes" > "$FAKE_STATE/kept""#,
    );
    let report = fake.stdout_of(&["clean", "1"]);
    assert_eq!(fake.record(&(last + 1).to_string())["resumed_from"], last);
    assert!(!fake.call(last + 1).0.iter().any(|a| a == "--resume"));
    assert_eq!(fake.read_state("continued"), "progress\n");
    assert_eq!(
        fake.git("show super-code/1/result:out.txt"),
        "hello\nprogress\n"
    );
    assert_has(&report, &["How would you like to finish job 1?"]);
}

#[test]
fn interrupted_conflict_resolution_keeps_the_index_and_resumes_the_same_checkout() {
    let fake = crate::support::job::merged_with_mode(VALIDATION, &[], "commit");
    fake.commit("out.txt", "theirs\n", "theirs");
    crate::support::job::act(&fake, "", "echo 'theirs' > out.txt");
    fake.set("stdout-4", QUOTA);
    let message = fake.refused(&["packets", "verify", "1"], 1);
    assert_has(&message, &["run 4", "capacity", "super-code clean 1"]);
    let previous = fake.record("4");
    let checkout = std::path::Path::new(previous["cwd"].as_str().unwrap());
    assert_eq!(
        fs::read_to_string(checkout.join("out.txt")).unwrap(),
        "theirs\n"
    );
    assert_eq!(fake.git("log --format=%s"), "theirs\nbase\n");
    fake.set("act", "echo hello >> out.txt");
    assert_has(
        &fake.stdout_of(&["clean", "1"]),
        &["an agent resolved conflicts in out.txt"],
    );
    let run = fake.record("5");
    assert_eq!(run["resumed_from"], 4);
    assert_eq!(run["cwd"], previous["cwd"]);
    assert_eq!(fake.read("out.txt"), "theirs\nhello\n");
    assert!(!checkout.exists());
}

#[test]
fn cleanup_refuses_a_changed_validation_even_after_the_build_commit() {
    let fake = crate::support::job::merged_with_mode(VALIDATION, &[], "none");
    fake.packets("verify");
    let last = fake.calls();
    fake.write_job(
        "o1/validation.yaml",
        &VALIDATION.replace("grep -q hello out.txt", "touch changed"),
    );
    let refused = fake.refused(&["clean", "1"], 1);
    assert_eq!(fake.stdout_of(&["halt", "show"]), "");
    assert_has(&refused, &["validation-changed"]);
    assert_eq!(fake.calls(), last);
}

#[test]
fn a_cleanup_cannot_keep_a_paused_workers_edit_even_after_the_owner_returns() {
    let fake = crate::support::job::merged(VALIDATION, &[]);
    let owner = fake.calls() + 1;
    let worker = owner + 1;
    fake.set(
        &format!("stdout-{worker}"),
        r#"{"type":"result","session_id":"unfinished-cleanup","result":"partial"}"#,
    );
    let keep = r#"super-code clean keep --concern ergonomics --message 'Review notes' > "$FAKE_STATE/kept" 2>&1"#;
    crate::support::job::act(
        &fake,
        &format!("super-code run --tier small 'add note' > \"$FAKE_STATE/worker\"\n{keep}"),
        "echo partial >> out.txt; super-code pause database",
    );
    fake.rejects(&["packets", "verify", "1"], "database");
    assert_has(&fake.read_state("kept"), &["paused", "database"]);
    crate::support::job::act(
        &fake,
        &format!("super-code run --tier small replacement > \"$FAKE_STATE/replaced\" 2>&1\n{keep}"),
        "echo overwritten > out.txt",
    );
    fake.rejects(&["clean", "1"], "database");
    assert_has(&fake.read_state("replaced"), &["paused", "database"]);
    assert_has(&fake.read_state("kept"), &["paused", "database"]);
    assert_has(
        &fake.stdout_of(&["watch", "--once"]),
        &["status=paused", "interruption=database"],
    );
    assert_eq!(fake.git("show super-code/1/merged:out.txt"), "hello\n");
    crate::support::job::act(
        &fake,
        &format!("super-code run --resume {worker} </dev/null > \"$FAKE_STATE/resumed\"\n{keep}"),
        "echo complete >> out.txt",
    );
    fake.stdout_of(&["clean", "1"]);
    assert_eq!(
        fake.git("show super-code/1/result:out.txt"),
        "hello\npartial\ncomplete\n"
    );
    assert_eq!(
        fake.record(&fake.calls().to_string())["resumed_from"],
        worker
    );
}

#[test]
fn a_lost_keep_receipt_replays_only_the_approved_commit() {
    for extra_commit in [false, true] {
        let fake = crate::support::job::merged(VALIDATION, &[]);
        let db = rusqlite::Connection::open(fake.path("store/runs.db")).unwrap();
        db.execute_batch("CREATE TRIGGER missed_receipt BEFORE INSERT ON clean_step WHEN NEW.step LIKE 'keep-%' BEGIN SELECT RAISE(ABORT, 'lost receipt'); END").unwrap();
        crate::support::job::act(
            &fake,
            r#"echo changes >> out.txt
super-code clean keep --concern ergonomics --message 'Review notes' > "$FAKE_STATE/kept" 2>&1"#,
            "true",
        );
        fake.super_code(&["packets", "verify", "1"])
            .assert()
            .code(1);
        assert!(fake.job_file("clean/pending-keep.json").is_file());
        assert_eq!(
            fake.git("show super-code/1/merged:out.txt"),
            "hello\nchanges\n"
        );
        db.execute_batch("DROP TRIGGER missed_receipt").unwrap();
        let calls = fake.calls();
        if extra_commit {
            let tree = fake.path("work-super-code/1/merged");
            crate::support::job::git(
                &fake,
                &[
                    "-C",
                    tree.to_str().unwrap(),
                    "commit",
                    "--allow-empty",
                    "-m",
                    "unrecorded",
                ],
            );
            fake.rejects(&["clean", "1"], "does not match");
            assert!(fake.job_file("clean/pending-keep.json").is_file());
            assert_eq!(
                fake.query::<i64>("SELECT COUNT(*) FROM clean_step WHERE step='keep-1'"),
                [0]
            );
        } else {
            fake.stdout_of(&["clean", "1"]);
            assert_eq!(
                fake.git("show super-code/1/result:out.txt"),
                "hello\nchanges\n"
            );
            assert!(!fake.job_file("clean/pending-keep.json").exists());
            assert_eq!(
                fake.query::<String>("SELECT status FROM clean_step WHERE step LIKE 'keep-%'"),
                ["committed"]
            );
        }
        assert_eq!(fake.calls(), calls);
    }
}

const KEEP_NOTES: &str = r#"super-code clean keep --concern ergonomics --message 'Review notes' > "$FAKE_STATE/kept" 2>&1"#;

fn assert_checked_edits_restored(fake: &crate::support::Fake) {
    let merged = "super-code/1/merged";
    assert_eq!(fake.git(&format!("show {merged}:kept.txt")), "kept\n");
    assert_eq!(fake.git(&format!("show {merged}:out.txt")), "hello\n");
    assert_eq!(
        fake.git("-C ../work-super-code/1/merged show :out.txt"),
        "hello\nchanges\n"
    );
    assert_eq!(
        fake.git("-C ../work-super-code/1/merged status --porcelain"),
        "M  out.txt\n"
    );
    assert!(!fake.job_file("clean/pending-keep.json").exists());
    assert_eq!(
        fake.query::<i64>(
            "SELECT COUNT(*) FROM clean_step WHERE step LIKE 'keep-%' AND status='committed'"
        ),
        [0]
    );
    let patch = fs::read_dir(fake.job_file("clean"))
        .unwrap()
        .flatten()
        .find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("checked-keep-")
        })
        .expect("saved approved patch");
    let patch = fs::read_to_string(patch.path()).unwrap();
    assert_has(&patch, &["+changes"]);
    assert!(!patch.contains("kept.txt"));
}

#[test]
fn cleanup_rejects_hook_edits_outside_the_checked_tree_and_can_retry() {
    for edit in [
        "echo rogue > kept.txt; git add kept.txt",
        "if grep -q kept kept.txt; then echo rogue > kept.txt; exit 1; fi",
        "echo rogue > kept.txt",
    ] {
        let fake = crate::support::job::merged(VALIDATION, &[]);
        let hook = crate::support::job::hook(
            &fake,
            &format!("#!/bin/sh\nif grep -q changes out.txt; then {edit}; fi\n"),
        );
        crate::support::job::act(
            &fake,
            &format!("echo changes >> out.txt\n{KEEP_NOTES}"),
            "true",
        );
        fake.set("stdout-3", QUOTA);
        fake.rejects(&["packets", "verify", "1"], "capacity");
        assert_has(
            &fake.read_state("kept"),
            &["hook changed", "not kept", "restored"],
        );
        assert_checked_edits_restored(&fake);
        fs::remove_file(hook).unwrap();
        fake.set("act", KEEP_NOTES);
        fake.stdout_of(&["clean", "1"]);
        assert_has(&fake.read_state("kept"), &["every must passed"]);
        assert_eq!(
            fake.git("show super-code/1/result:out.txt"),
            "hello\nchanges\n"
        );
        assert_eq!(fake.git("show super-code/1/result:kept.txt"), "kept\n");
    }
}

#[test]
fn a_pending_cleanup_hash_does_not_approve_a_different_tree() {
    let fake = crate::support::job::merged(VALIDATION, &[]);
    let db = rusqlite::Connection::open(fake.path("store/runs.db")).unwrap();
    db.execute_batch("CREATE TRIGGER missed_receipt BEFORE INSERT ON clean_step WHEN NEW.step LIKE 'keep-%' BEGIN SELECT RAISE(ABORT, 'lost receipt'); END").unwrap();
    crate::support::job::act(
        &fake,
        &format!("echo changes >> out.txt\n{KEEP_NOTES}"),
        "true",
    );
    fake.super_code(&["packets", "verify", "1"])
        .assert()
        .code(1);
    db.execute_batch("DROP TRIGGER missed_receipt").unwrap();
    // Simulate an older CLI that saved the hook's actual hash alongside
    // the approved tree before losing the acknowledgement.
    fs::write(fake.path("work-super-code/1/merged/kept.txt"), "rogue\n").unwrap();
    fake.git("-C ../work-super-code/1/merged commit --amend --no-edit -a");
    let path = "clean/pending-keep.json";
    let mut receipt: serde_json::Value = serde_json::from_str(&fake.read_job(path)).unwrap();
    receipt["hash"] = fake.git("rev-parse super-code/1/merged").trim().into();
    fake.write_job(path, &receipt.to_string());
    let calls = fake.calls();
    fake.rejects(&["clean", "1"], "hook changed");
    assert_checked_edits_restored(&fake);
    assert_eq!(fake.calls(), calls);
}
