//! Provides real Git scenarios for snapshots and hooks, to support validated commits
//! so that tracked files survive and output left by checks stays out.

use std::fs;

use crate::support::job::{VALIDATION, hook, merged, packets_of, ready, started};
use crate::support::{assert_has, stdout};

#[test]
fn launch_recovers_if_the_parent_dies_after_git_creates_the_base_or_worktree() {
    for operation in ["update-ref refs/super-code/1/base", "worktree add"] {
        let fake = ready(VALIDATION);
        crate::support::job::commit_base(&fake);
        fake.write("draft", "in the snapshot");
        // Interrupt the CLI after Git succeeded but before control returns
        // to the launcher. All commands here use the disposable checkout.
        fake.install_script(
            "git",
            &format!(
                r#"#!/bin/sh
export PATH=/usr/bin:/bin
git "$@" || exit $?
case "$*" in
    *"{operation} "*) if mkdir "$FAKE_STATE/interrupted" 2>/dev/null; then kill -KILL "$PPID"; fi ;;
esac
"#
            ),
        );
        fake.super_code(&["packets", "start", "1"])
            .assert()
            .failure();
        assert!(fake.path("state/interrupted").is_dir());
        let base = fake.git("rev-parse refs/super-code/1/base");
        fake.write("draft", "later edits");
        let packets = fake.start_job();
        assert_eq!(fake.git("rev-parse refs/super-code/1/base"), base);
        for (_, tree) in packets {
            assert_eq!(
                fs::read_to_string(tree.join("draft")).unwrap(),
                "in the snapshot"
            );
        }
        assert_eq!(fake.read("draft"), "later edits");
    }
}

#[test]
fn a_snapshot_stops_when_git_cannot_supply_the_original_index() {
    let fake = ready(VALIDATION);
    crate::support::job::commit_base(&fake);
    fake.install_script(
        "git",
        r#"#!/bin/sh
case "$*" in
    *"--git-path index") printf '%s\n' "$FAKE_STATE"; exit 0 ;;
esac
exec /usr/bin/git "$@"
"#,
    );
    let failed = fake
        .super_code(&["packets", "start", "1"])
        .assert()
        .failure();
    assert_has(
        &String::from_utf8_lossy(&failed.get_output().stderr),
        &["copy the Git index"],
    );
    assert_eq!(fake.git("for-each-ref refs/super-code/1"), "");
    fake.assert_no_trees();
}

#[test]
fn the_base_keeps_ignored_tracked_files_and_leaves_the_index_intact() {
    let fake = ready(VALIDATION);
    fake.git("init -q");
    fake.write(".gitignore", "local.cfg\n");
    fake.write("local.cfg", "kept\n");
    fake.write("staged.cfg", "staged\n");
    fake.git("add -f .gitignore local.cfg");
    fake.git("commit -qm base");
    fake.write(".gitignore", "local.cfg\nstaged.cfg\n");
    fake.git("add -f staged.cfg");
    fake.write("local.cfg", "edited\n");
    let index = fake.git("diff --cached");
    fake.start_job();
    let base = |file: &str| fake.git(&format!("show refs/super-code/1/base:{file}"));
    assert_eq!(base("staged.cfg"), "staged\n");
    assert_eq!(base("local.cfg"), "edited\n");
    let diff = fake.git("diff --name-status HEAD refs/super-code/1/base -- local.cfg");
    assert_eq!(diff, "M\tlocal.cfg\n");
    assert_eq!(fake.git("diff --cached"), index);
}

#[test]
fn verification_can_resume_after_a_hook_refusal() {
    let fake = merged(VALIDATION, &[]);
    let error = "lint: out.txt is not allowed";
    let refusing = hook(&fake, &format!("#!/bin/sh\necho '{error}'\nexit 1\n"));
    let head = fake.git("rev-parse HEAD");
    let refusal = fake.refused(&["packets", "verify", "1"], 1);
    assert_has(
        &refusal,
        &["the repository's hooks refused the commit", error],
    );
    assert_eq!(fake.git("rev-parse HEAD"), head);
    fs::remove_file(refusing).unwrap();
    fake.verify_has("Committed: ");
    fake.deliver("merge");
    assert_ne!(fake.git("rev-parse HEAD"), head);
}

#[test]
fn a_hook_rewrite_is_added_while_check_output_is_discarded() {
    let checking = VALIDATION.replace(
        "run: grep -q hello out.txt",
        "run: test -z \"$GIT_DIR\" && { case \"$PWD\" in */merged) echo left >> kept.txt ;; esac; grep -q hello out.txt; }",
    );
    let (fake, packets) = started(&checking, &[]);
    fake.merge_work(&packets, "out.txt", "hello");
    hook(
        &fake,
        "#!/bin/sh\n[ \"$(tail -c 1 out.txt)\" = \"\" ] && exit 0\necho >> out.txt\necho 'fixed end of out.txt'\nexit 1\n",
    );
    let mut verify = fake.super_code(&["packets", "verify", "1"]);
    verify.env("GIT_DIR", fake.path("elsewhere/.git"));
    assert_has(
        &stdout(verify),
        &[
            " A hook rewrote out.txt and they were added.",
            "   M1 pass  run by super-code on the merged tree\n",
        ],
    );
    fake.deliver("merge");
    assert_eq!(fake.git("show HEAD:out.txt"), "hello\n");
    assert_eq!(fake.git("show HEAD:kept.txt"), "kept\n");
}

#[test]
fn an_invalid_hook_rewrite_cannot_get_a_validation_receipt() {
    for (rewrite, edited) in [
        (
            "if grep -q hello out.txt; then echo broken > out.txt; exit 1; fi",
            false,
        ),
        ("echo broken > out.txt; git add -- out.txt", true),
    ] {
        let fake = merged(VALIDATION, &[]);
        let before = fake.git("rev-parse super-code/1/merged");
        let tree = fake.path("work-super-code/1/merged");
        if edited {
            // Distinguish the checked files from both HEAD and the index.
            fs::write(tree.join("kept.txt"), "staged\n").unwrap();
            fake.git("-C ../work-super-code/1/merged add kept.txt");
            fs::write(tree.join("kept.txt"), "working\n").unwrap();
        }
        let script = hook(&fake, &format!("#!/bin/sh\n{rewrite}\n"));
        let error = fake.refused(&["packets", "verify", "1"], 1);
        assert_has(&error, &["M1 FAIL", "hooks", "super-code packets verify 1"]);
        assert_eq!(fake.calls(), 2);
        assert_eq!(
            fake.query::<i64>("SELECT COUNT(*) FROM validated_commit"),
            [0]
        );
        assert_eq!(fake.git("rev-parse super-code/1/merged"), before);
        assert_eq!(fs::read_to_string(tree.join("out.txt")).unwrap(), "hello\n");
        if edited {
            assert_eq!(
                fs::read_to_string(tree.join("kept.txt")).unwrap(),
                "working\n"
            );
            assert_eq!(
                fake.git("-C ../work-super-code/1/merged show :kept.txt"),
                "staged\n"
            );
        }
        let saved = super::master::report(&fake, &["resume", "1"]);
        assert!(saved["validated"].is_null());
        assert_eq!(saved["next"], "super-code packets verify 1");
        fs::remove_file(script).unwrap();
        fake.verify_has("Committed: ");
        assert_eq!(fake.git("show super-code/1/result:out.txt"), "hello\n");
    }
}

fn with_commit_subject(reply: &str) -> crate::support::Fake {
    let fake = merged(VALIDATION, &[]);
    let agent = "{vendor: claude, model: haiku, effort: low, skills: [git-commit]}";
    let config = crate::support::job::CONFIG;
    fake.write_config("default", &format!("{config}git-commit: {agent}\n"));
    fake.install_super_skills();
    fs::create_dir(fake.path("state/git-commit")).unwrap();
    fake.set("git-commit/SKILL.md", "Use a short imperative subject.");
    fake.set("stdout-3", reply);
    fake
}

#[test]
fn a_subject_quota_saves_validation_once_and_defers_cleanup() {
    let fake = with_commit_subject(
        r#"{"type":"result","is_error":true,"session_id":"subject","result":"Usage limit reached"}"#,
    );
    let verify = ["packets", "verify", "1"];
    let output = fake.super_code(&verify).assert().code(1);
    let result = output.get_output();
    assert_has(
        &String::from_utf8_lossy(&result.stdout),
        &["Committed: ", "Used the brief", "git-commit run 3"],
    );
    assert_has(
        &crate::support::stderr_of(result),
        &["run 3", "capacity", "super-code clean 1"],
    );
    assert_eq!(fake.calls(), 3);
    assert_eq!(fake.record("3")["step"], "git-commit");
    let saved = super::master::report(&fake, &["resume", "1"]);
    let hash = saved["validated"].as_str().unwrap();
    assert_eq!(saved["status"], "paused");
    assert_eq!(
        saved["interruption"],
        serde_json::json!({"run": 3, "reason": "capacity"})
    );
    assert_eq!(saved["next"], "super-code clean 1");
    assert_has(
        &fake.stdout_of(&["watch", "--once"]),
        &[
            "job=1 status=paused",
            "interrupted_run=3 interruption=capacity",
        ],
    );
    assert_eq!(fake.git("rev-parse super-code/1/merged").trim(), hash);
    assert_eq!(
        fake.git("log -1 --format=%s super-code/1/merged"),
        "Write out.txt.\n"
    );
    fake.rejects(&verify, "already");
    assert_eq!(fake.calls(), 3);
    fake.stdout_of(&["clean", "1"]);
    assert_eq!(fake.calls(), 4);
    assert_eq!(fake.record("4")["purpose"], "code-clean-orchestration");
    assert!(super::master::report(&fake, &["resume", "1"])["interruption"].is_null());
    assert_eq!(
        fake.query::<String>("SELECT hash FROM validated_commit"),
        [hash]
    );
}

#[test]
fn a_hook_refusal_after_a_subject_outage_does_not_launch_a_repair() {
    let fake =
        with_commit_subject(r#"{"type":"result","is_error":true,"result":"Usage limit reached"}"#);
    hook(
        &fake,
        "#!/bin/sh\necho 'blocked by repository rules'\nexit 1\n",
    );
    let error = fake.refused(&["packets", "verify", "1"], 1);
    assert_has(
        &error,
        &[
            "blocked by repository rules",
            "capacity",
            "super-code packets verify 1",
        ],
    );
    assert_eq!(fake.calls(), 3);
    assert!(super::master::report(&fake, &["resume", "1"])["validated"].is_null());
}

#[test]
fn an_unusable_subject_without_an_interruption_keeps_the_brief_and_proceeds() {
    let fake = with_commit_subject(&crate::support::streams::claude_stream("no subject"));
    fake.verify_has("Used the brief because git-commit run 3 returned no usable subject.");
    assert_eq!(fake.calls(), 4);
    assert_eq!(fake.record("4")["purpose"], "code-clean-orchestration");
}

#[test]
fn a_nested_project_runs_checks_in_its_folder_and_merges_the_whole_repository() {
    let fake = ready(VALIDATION);
    fake.write("../.gitignore", "/bin/\n/state/\n/store/\n/codex-home/\n");
    fake.write("../shared.txt", "shared\n");
    fake.git("init -q -b main ..");
    fake.git("-C .. add -A");
    fake.git("-C .. commit -qm base");
    let trees = tempfile::tempdir().unwrap();
    let mut start = fake.super_code(&["packets", "start", "1"]);
    start.env("SUPER_CODE_TREES", trees.path());
    let packets = packets_of(&stdout(start));
    fake.wait_for_runs_to_end();
    let work = &packets[0].1;
    assert!(work.ends_with("1/o1/work"), "{}", work.display());
    fs::write(work.join("../beside.txt"), "new\n").unwrap();
    fake.merge_work(&packets, "out.txt", "hello\n");
    fake.verify_has("   M1 pass  run by super-code on the merged tree\n");
    fake.deliver("merge");
    let files = fake.git("ls-tree -r --full-tree --name-only HEAD");
    assert_has(&files, &["work/out.txt\n", "beside.txt\n", "shared.txt\n"]);
}

fn titled_job() -> crate::support::Fake {
    with_commit_subject(&crate::support::streams::claude_stream(
        r#"{"subject":"Give greetings"}"#,
    ))
}

fn assert_original_validation(fake: &crate::support::Fake, hash: &str) {
    assert_eq!(fake.calls(), 4);
    assert_eq!(fake.record("4")["purpose"], "code-clean-orchestration");
    assert_eq!(
        fake.query::<String>("SELECT hash FROM validated_commit"),
        [hash.trim()]
    );
    assert_eq!(
        fake.git("log -1 --format=%s super-code/1/result"),
        "Give greetings\n"
    );
    assert!(!fake.job_file("pending-validation.json").exists());
    assert!(!fake.path("state/repeated-hook").exists());
}

#[test]
fn a_lost_validation_receipt_reuses_only_the_same_verified_candidate() {
    let fake = titled_job();
    let db = rusqlite::Connection::open(fake.path("store/runs.db")).unwrap();
    db.execute_batch("CREATE TRIGGER missed_receipt BEFORE INSERT ON validated_commit BEGIN SELECT RAISE(ABORT, 'lost receipt'); END").unwrap();
    let verify = ["packets", "verify", "1"];
    // This rewrite still meets the confirmed requirements. Its checked
    // tree, rather than the one before the hook, must survive the outage.
    let script = hook(
        &fake,
        "#!/bin/sh\necho 'hello world' > out.txt\ngit add out.txt\n",
    );
    let failed = fake.super_code(&verify).assert().failure();
    assert_has(
        &crate::support::stderr_of(failed.get_output()),
        &["lost receipt"],
    );
    assert_eq!(fake.calls(), 3);
    let hash = fake.git("rev-parse super-code/1/merged");
    assert_eq!(
        fake.git("log -1 --format=%s super-code/1/merged"),
        "Give greetings\n"
    );
    assert!(fake.job_file("pending-validation.json").is_file());
    db.execute_batch("DROP TRIGGER missed_receipt").unwrap();
    fs::remove_file(script).unwrap();

    // Neither unstaged edits, a changed index alone, nor a new commit of
    // the same tree may borrow the earlier validation.
    let file = fake.path("work-super-code/1/merged/out.txt");
    fs::write(&file, "different\n").unwrap();
    fake.rejects(&verify, "does not match");
    assert_eq!(fs::read_to_string(&file).unwrap(), "different\n");
    fake.git("-C ../work-super-code/1/merged add out.txt");
    fs::write(&file, "hello world\n").unwrap();
    fake.rejects(&verify, "does not match");
    assert_eq!(
        fake.git("-C ../work-super-code/1/merged show :out.txt"),
        "different\n"
    );
    fake.git("-C ../work-super-code/1/merged reset -q HEAD -- out.txt");
    fake.git("-C ../work-super-code/1/merged commit --allow-empty -qm unverified");
    fake.rejects(&verify, "does not match");
    assert_eq!(fake.calls(), 3);
    assert_eq!(
        fake.query::<i64>("SELECT COUNT(*) FROM validated_commit"),
        [0]
    );
    fake.git(&format!(
        "-C ../work-super-code/1/merged reset -q --soft {hash}"
    ));
    hook(
        &fake,
        "#!/bin/sh\ntouch \"$FAKE_STATE/repeated-hook\"\nexit 1\n",
    );
    fake.verify_has("Subject by git-commit run 3");
    assert_original_validation(&fake, &hash);
    assert_eq!(
        fake.git("show super-code/1/result:out.txt"),
        "hello world\n"
    );
}

#[test]
fn validation_recovers_after_git_returns_and_rechecks_a_hook_rewrite() {
    for broken in [false, true] {
        let fake = titled_job();
        let before = fake.git("rev-parse super-code/1/merged");
        if broken {
            hook(&fake, "#!/bin/sh\necho broken > out.txt\ngit add out.txt\n");
        }
        fake.install_script(
            "git",
            r#"#!/bin/sh
export PATH=/usr/bin:/bin
git "$@" || exit $?
case "$*" in
    *"commit -q --allow-empty -F "*) if mkdir "$FAKE_STATE/interrupted" 2>/dev/null; then kill -KILL "$PPID"; fi ;;
esac
"#,
        );
        let verify = ["packets", "verify", "1"];
        fake.super_code(&verify).assert().failure();
        assert!(fake.path("state/interrupted").is_dir());
        assert_eq!(fake.calls(), 3);
        let landed = fake.git("rev-parse super-code/1/merged");
        assert_ne!(landed, before);
        hook(
            &fake,
            "#!/bin/sh\ntouch \"$FAKE_STATE/repeated-hook\"\nexit 1\n",
        );
        if broken {
            // An outage during the recheck has no verdict. A second retry
            // must still check this exact candidate before rejecting it.
            let db = rusqlite::Connection::open(fake.path("store/runs.db")).unwrap();
            db.execute_batch("CREATE TRIGGER missed_check BEFORE INSERT ON check_record WHEN NEW.phase='verify' BEGIN SELECT RAISE(ABORT, 'lost check'); END").unwrap();
            let failed = fake.super_code(&verify).assert().failure();
            assert_has(
                &crate::support::stderr_of(failed.get_output()),
                &["lost check"],
            );
            assert_eq!(fake.git("rev-parse super-code/1/merged"), landed);
            assert!(fake.job_file("pending-validation.json").is_file());
            db.execute_batch("DROP TRIGGER missed_check").unwrap();
            fake.rejects(&verify, "M1 FAIL");
            assert_eq!(fake.calls(), 3);
            assert_eq!(
                fake.query::<i64>("SELECT COUNT(*) FROM validated_commit"),
                [0]
            );
            assert_eq!(fake.git("rev-parse super-code/1/merged"), before);
            assert_eq!(fake.git("show super-code/1/merged:out.txt"), "hello\n");
            assert!(!fake.job_file("pending-validation.json").exists());
            assert!(!fake.path("state/repeated-hook").exists());
        } else {
            fake.verify_has("Subject by git-commit run 3");
            assert_original_validation(&fake, &landed);
        }
    }
}

#[test]
fn an_interrupted_soft_reset_reuses_the_subject_and_preserves_the_merge_on_refusal() {
    let fake = titled_job();
    let before = fake.git("rev-parse super-code/1/merged");
    fake.install_script(
        "git",
        r#"#!/bin/sh
export PATH=/usr/bin:/bin
git "$@" || exit $?
case "$*" in
    *"reset -q --soft "*) if mkdir "$FAKE_STATE/interrupted" 2>/dev/null; then kill -KILL "$PPID"; fi ;;
esac
"#,
    );
    let verify = ["packets", "verify", "1"];
    fake.super_code(&verify).assert().failure();
    assert!(fake.path("state/interrupted").is_dir());
    assert_eq!(fake.calls(), 3);
    assert_ne!(fake.git("rev-parse super-code/1/merged"), before);
    hook(
        &fake,
        "#!/bin/sh\necho 'blocked by repository rules'\nexit 1\n",
    );
    // An ordinary hook refusal is given to a repair worker. Pause that
    // worker immediately to observe the restored merge before it edits.
    fake.set(
        "stdout-4",
        r#"{"type":"result","is_error":true,"result":"Usage limit reached"}"#,
    );
    fake.rejects(&verify, "capacity");
    assert_eq!(fake.calls(), 4);
    assert_eq!(fake.record("4")["purpose"], "tier-strong");
    assert_eq!(fake.git("rev-parse super-code/1/merged"), before);
    assert_eq!(fake.git("show super-code/1/merged:out.txt"), "hello\n");
    assert!(!fake.job_file("pending-validation.json").exists());
}
