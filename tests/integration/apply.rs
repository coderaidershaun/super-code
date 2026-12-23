//! Provides tests of applying commits to the start branch, to support safe delivery
//! so that later edits, commits and checkouts remain the person's own.

use crate::support::job::{
    VALIDATION, act, edit_table, merged_with_mode, started_with_mode, written,
};
use crate::support::{Fake, assert_has};

fn merged() -> Fake {
    merged_with_mode(VALIDATION, &[], "commit")
}

#[test]
fn applying_preserves_drafts_and_cleans_up_only_the_delivered_result() {
    let fake = merged();
    let report = fake.packets("verify");
    assert_has(
        &report,
        &[
            "Applied: 1 commit(s) on your branch ",
            "Your uncommitted changes stay uncommitted.",
            "Removed: 3 worktree(s) and 3 local branch(es) of job 1, now that its result is on your branch.\n",
        ],
    );
    assert_eq!(fake.read("out.txt"), "hello\n");
    assert_eq!(fake.git("log --format=%s"), "Write out.txt.\nbase\n");
    assert_has(&fake.git("status --porcelain"), &["?? draft.txt\n"]);
    fake.assert_no_trees();
    assert_eq!(fake.git("for-each-ref refs/heads/super-code"), "");
    let again = fake.stdout_of(&["clean", "1"]);
    let (summary, details) = again.split_at(again.find("\nClean-up of job 1").unwrap());
    assert!(!again.contains("Not pushed"));
    assert!(report.starts_with(summary) && report.ends_with(details));
}

#[test]
fn a_branch_without_commits_adopts_the_original_files_first() {
    let fake = written(VALIDATION);
    edit_table(&fake, &[("apply: ask", "apply: commit")]);
    fake.packets("ready");
    fake.git("init -q");
    fake.write("draft.txt", "draft\n");
    fake.merge_work(&fake.start_job(), "out.txt", "hello\n");
    let report = fake.packets("verify");
    assert_has(
        &report,
        &["It had no commit when the job started, so its first commit now holds"],
    );
    assert!(!report.contains("Not applied"));
    assert_eq!(
        fake.git("log --format=%s"),
        "Write out.txt.\nsuper-code: the base of job 1\n"
    );
    assert_eq!(fake.git("show HEAD^:draft.txt"), "draft\n");
    assert_eq!(fake.git("status --porcelain"), "");
}

#[test]
fn delivery_targets_the_start_branch_even_if_it_moved_or_was_left() {
    let fake = merged();
    fake.commit("mine.txt", "mine\n", "mine");
    fake.verify_has("Applied: 1 commit(s)");
    assert_eq!(fake.git("log --format=%s"), "Write out.txt.\nmine\nbase\n");

    let fake = merged();
    fake.git("switch -qc elsewhere");
    fake.verify_has("It was not checked out, so no file of yours changed.");
    assert!(!fake.project_file("out.txt").exists());
    assert_eq!(fake.git("show main:out.txt"), "hello\n");
    assert_eq!(fake.git("log --format=%s elsewhere"), "base\n");

    let fake = merged();
    fake.git("branch -m renamed");
    fake.verify_has("Not applied: your branch main no longer exists");
    assert_eq!(fake.git("log --format=%s renamed"), "base\n");
    assert_eq!(fake.git("show super-code/1/merged:out.txt"), "hello\n");
}

#[test]
fn conflicting_work_stays_put_until_clean_is_retried() {
    let fake = merged();
    fake.write("out.txt", "mine\n");
    let report = fake.packets("verify");
    assert!(report.starts_with("NOT DONE: "));
    let explanation = "  - Not applied: your uncommitted changes to out.txt conflict with the job's change, so \
         nothing was applied: your branch and your changes are as they were. Commit or stash them \
         first. The result is committed on the branch super-code/1/merged; to bring it onto your \
         branch, run `super-code clean 1`, which runs only this step again (the clean-up itself is done).\n";
    assert_has(&report, &[explanation]);
    assert_eq!(fake.read("out.txt"), "mine\n");
    assert_eq!(fake.git("log --format=%s"), "base\n");
    assert_eq!(fake.git("stash list"), "");
    std::fs::remove_file(fake.project_file("out.txt")).unwrap();
    assert_has(&fake.stdout_of(&["clean", "1"]), &["Applied: 1 commit(s)"]);
    assert_eq!(fake.read("out.txt"), "hello\n");
}

#[test]
fn compatible_local_edits_stay_uncommitted_on_top() {
    let (fake, packets) = started_with_mode(VALIDATION, &[], "commit");
    std::fs::write(packets[0].1.join("kept.txt"), "kept\nfrom the job\n").unwrap();
    fake.merge_work(&packets, "out.txt", "hello\n");
    fake.write("kept.txt", "mine\nkept\n");
    fake.verify_has("Your uncommitted changes, also to kept.txt, stay uncommitted on top.");
    assert_eq!(fake.git("show HEAD:kept.txt"), "kept\nfrom the job\n");
    assert_eq!(fake.read("kept.txt"), "mine\nkept\nfrom the job\n");
    assert_eq!(fake.git("stash list"), "");
}

#[test]
fn conflict_resolution_requires_clean_markers_and_passing_checks() {
    let fixed = r#"printf 'hello\ntheirs\n' > out.txt"#;
    let success = "(an agent resolved conflicts in out.txt)";
    let markers = "stopped on conflicts in out.txt, and the agent left conflict markers.";
    let failed = "after the agent's resolution a check still fails";
    for (script, expected, contents) in [
        (fixed, success, "hello\ntheirs\n"),
        ("", markers, "theirs\n"),
        ("echo broken > out.txt", failed, "theirs\n"),
    ] {
        let fake = merged();
        act(&fake, "", script);
        fake.commit("out.txt", "theirs\n", "theirs");
        let report = fake.packets("verify");
        assert_has(&report, &[expected]);
        assert_eq!(fake.git("show HEAD:out.txt"), contents);
        assert_eq!(fake.read("out.txt"), contents);
        if contents == "theirs\n" {
            assert_has(&report, &["  - Not applied: bringing the job's commit "]);
            assert_eq!(fake.git("log --format=%s"), "theirs\nbase\n");
        }
        if expected == failed {
            assert_has(&report, &["Resolver edits are saved at "]);
            let patch = saved_patch(&fake, "rejected-");
            crate::support::job::git(&fake, &["apply", patch.to_str().unwrap()]);
            assert_eq!(fake.read("out.txt"), "broken\n");
        }
    }
}

fn saved_patch(fake: &Fake, prefix: &str) -> std::path::PathBuf {
    std::fs::read_dir(fake.job_file("clean"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|file| {
            file.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(prefix)
        })
        .expect("saved resolver patch")
}

#[test]
fn a_checked_resolution_is_recoverable_when_local_edits_block_delivery() {
    let fake = merged();
    fake.commit("out.txt", "theirs\n", "theirs");
    fake.write("out.txt", "mine\n");
    act(&fake, "", "printf 'hello\\ntheirs\\n' > out.txt");
    let report = fake.packets("verify");
    assert_has(&report, &["Not applied:", "Resolver edits are saved at "]);
    assert_eq!(fake.read("out.txt"), "mine\n");
    assert_eq!(fake.git("show HEAD:out.txt"), "theirs\n");
    let patch = saved_patch(&fake, "replay-");
    fake.write("out.txt", "theirs\n");
    crate::support::job::git(&fake, &["apply", patch.to_str().unwrap()]);
    assert_eq!(fake.read("out.txt"), "hello\ntheirs\n");
}

fn interrupt(fake: &Fake, operation: &str) {
    fake.install_script(
        "git",
        &format!(
            r#"#!/bin/sh
export PATH=/usr/bin:/bin
git "$@" || exit $?
case "$*" in
  *"{operation}"*)
    if mkdir "$FAKE_STATE/interrupted" 2>/dev/null; then
      kill -KILL "$PPID"
    fi ;;
esac
"#
        ),
    );
    fake.super_code(&["packets", "verify", "1"])
        .assert()
        .failure();
    assert!(fake.path("state/interrupted").is_dir(), "{operation}");
}

#[test]
fn an_interrupted_handoff_restores_local_files_and_the_index_from_the_right_stash() {
    for operation in ["stash push -q", "merge -q --ff-only"] {
        let (fake, packets) = started_with_mode(VALIDATION, &[], "commit");
        std::fs::write(packets[0].1.join("kept.txt"), "kept\nfrom the job\n").unwrap();
        fake.merge_work(&packets, "out.txt", "hello\n");
        fake.write("kept.txt", "mine\nkept\n");
        fake.write("staged.txt", "staged\n");
        fake.git("add staged.txt");
        interrupt(&fake, operation);
        assert!(!fake.project_file("staged.txt").exists());
        fake.write("elsewhere.txt", "unrelated\n");
        assert!(fake.job_file("clean/replay.json").exists());
        fake.git("stash push -qu -m unrelated -- elsewhere.txt");
        let other = fake.git("rev-parse refs/stash");
        let runs = fake.calls();
        let report = fake.stdout_of(&["clean", "1"]);
        assert_has(&report, &["Applied: 1 commit(s)"]);
        assert_eq!(fake.calls(), runs);
        assert_eq!(fake.git("show HEAD:kept.txt"), "kept\nfrom the job\n");
        assert_eq!(fake.read("kept.txt"), "mine\nkept\nfrom the job\n");
        assert_eq!(fake.read("draft.txt"), "draft\n");
        assert_eq!(fake.git("show :staged.txt"), "staged\n");
        assert_eq!(fake.git("diff --cached --name-only"), "staged.txt\n");
        assert_eq!(fake.git("rev-parse refs/stash"), other);
        assert_eq!(fake.git("stash list").lines().count(), 1);
        assert!(!fake.project_file("elsewhere.txt").exists());
        fake.assert_no_trees();
    }
}

#[test]
fn a_finished_resolver_survives_interruption_during_staging_commit_or_handoff() {
    for operation in ["add -u", "cherry-pick --continue", "merge -q --ff-only"] {
        let fake = merged();
        fake.commit("out.txt", "theirs\n", "theirs");
        act(&fake, "", r#"printf 'hello\ntheirs\n' > out.txt"#);
        interrupt(&fake, operation);
        let run = fake.record("4");
        assert_eq!(run["status"], "completed");
        let checkout = std::path::Path::new(run["cwd"].as_str().unwrap());
        fake.set("act", "echo lost > out.txt");
        let report = fake.stdout_of(&["clean", "1"]);
        assert_eq!(fake.calls(), 4, "{operation}\n{report}");
        assert_has(&report, &["Applied: 1 commit(s)"]);
        assert_eq!(
            fake.git("log --format=%s"),
            "Write out.txt.\ntheirs\nbase\n"
        );
        assert_eq!(fake.read("out.txt"), "hello\ntheirs\n");
        assert!(!checkout.exists(), "leaked worktree at {operation}");
    }
}

#[test]
fn commits_after_a_resolved_conflict_must_also_pass_on_the_new_branch() {
    let checks = VALIDATION.replace(
        "grep -q hello out.txt",
        "grep -q hello out.txt && (! grep -q extra kept.txt || ! grep -q theirs out.txt)",
    );
    let fake = merged_with_mode(&checks, &[], "commit");
    fake.commit("out.txt", "theirs\n", "theirs");
    act(
        &fake,
        r#"echo extra >> kept.txt
           super-code clean keep --concern ergonomics --outside kept.txt --message "Extra line." > "$FAKE_STATE/kept" 2>&1"#,
        r#"printf 'hello\ntheirs\n' > out.txt"#,
    );
    let report = fake.packets("verify");
    assert_has(
        &report,
        &["Extra line.", "Not applied:", "a check still fails"],
    );
    assert_eq!(fake.git("show HEAD:out.txt"), "theirs\n");
    assert_eq!(fake.read("kept.txt"), "kept\n");
    assert_eq!(
        fake.git("show super-code/1/merged:kept.txt"),
        "kept\nextra\n"
    );
}

#[test]
fn a_new_commit_that_breaks_a_check_is_repaired_without_a_merge_conflict() {
    let checks = VALIDATION.replace(
        "grep -q hello out.txt",
        "grep -q hello out.txt && grep -q kept kept.txt",
    );
    let fake = merged_with_mode(&checks, &[], "commit");
    fake.commit("kept.txt", "mine\n", "mine");
    act(&fake, "", "echo kept >> kept.txt");
    fake.verify_has("an agent fitted the result to your branch's new commits");
    assert_eq!(fake.git("show HEAD:kept.txt"), "mine\nkept\n");
    assert_eq!(fake.git("show HEAD~2:kept.txt"), "mine\n");
}
