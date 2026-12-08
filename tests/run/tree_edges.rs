//! Tests the edges of a job's worktrees — two writers asked for at once, a stray file
//! beside the worktrees, a merge asked for after the validated commit — to support
//! commands an agent may run in any order so that none of them loses work or halts
//! the workflow for a reason that is not a fault.

use std::fs;

use crate::packets::VALIDATION;
use crate::support::stderr_of;
use crate::trees::{as_orchestrator, finish, git, started, started_job};

#[test]
fn two_worktrees_asked_for_at_once_are_both_made() {
    let (fake, packets) = started();
    let (run, _) = &packets[0];
    let ask = || {
        as_orchestrator(&fake, "o1", *run, &["tree", "new"])
            .output()
            .expect("tree new runs")
    };

    let (first, second) = std::thread::scope(|scope| {
        let first = scope.spawn(ask);
        let second = scope.spawn(ask);
        (first.join().expect("first"), second.join().expect("second"))
    });

    let said = stderr_of(&first) + &stderr_of(&second);
    assert!(first.status.success() && second.status.success(), "{said}");
    assert_ne!(
        first.stdout, second.stdout,
        "each writer has its own folder"
    );
    assert_eq!(fake.stdout_of(&["halt", "show"]), "", "no halt is raised");
}

#[test]
fn remove_leaves_a_stray_file_beside_the_worktrees_and_raises_no_halt() {
    let (fake, packets) = started();
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    fake.stdout_of(&["packets", "wait", "1"]);
    let folder = packets[0].1.parent().expect("the job's worktrees");
    fs::write(folder.join(".DS_Store"), "x").expect("a stray file");

    let removed = fake.stdout_of(&["packets", "remove", "1"]);

    assert_eq!(removed, "removed job=1 worktrees=2 branches=2\n");
    assert_eq!(fake.stdout_of(&["halt", "show"]), "", "no halt is raised");
    assert!(folder.join(".DS_Store").is_file(), "the file is not ours");
}

#[test]
fn merge_is_refused_once_the_validated_commit_exists() {
    let (fake, packets) = started();
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    fake.stdout_of(&["packets", "merge", "1"]);
    fake.stdout_of(&["packets", "verify", "1"]);
    let tip = git(&fake, &["rev-parse", "super-code/1/merged"]);

    let again = fake.super_code(&["packets", "merge", "1"]).assert().code(1);
    let applied = fake.super_code(&["packets", "apply", "1"]).assert().code(1);

    assert!(
        stderr_of(again.get_output()).contains("it is verified and committed already"),
        "{}",
        stderr_of(again.get_output())
    );
    assert_eq!(git(&fake, &["rev-parse", "super-code/1/merged"]), tip);
    assert!(
        stderr_of(applied.get_output()).contains("its result is committed on your branch already"),
        "{}",
        stderr_of(applied.get_output())
    );
}

#[test]
fn what_a_check_left_in_the_merged_tree_is_not_taken_for_a_hooks_rewrite() {
    // The must's command changes a tracked file, here only in the merged tree.
    let dirtying = VALIDATION.replace(
        "run: grep -q hello out.txt",
        "run: case \"$PWD\" in */merged) echo left >> kept.txt ;; esac; grep -q hello out.txt",
    );
    let (fake, packets) = started_job(&dirtying, &[]);
    finish(&fake, "o1", &packets[0], "hello");
    finish(&fake, "o2", &packets[1], "hello");
    fake.stdout_of(&["packets", "merge", "1"]);
    // A hook that rewrites out.txt and refuses once, so the commit is tried again.
    let hook = fake.project_file(".git/hooks/pre-commit");
    let fixer =
        "#!/bin/sh\n[ \"$(tail -c 1 out.txt)\" = \"\" ] && exit 0\necho >> out.txt\nexit 1\n";
    fs::write(&hook, fixer).expect("hook");
    let mut permissions = fs::metadata(&hook).expect("hook").permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
    fs::set_permissions(&hook, permissions).expect("executable");

    let report = fake.stdout_of(&["packets", "verify", "1"]);

    assert!(
        report.contains(" A hook rewrote out.txt and they were added."),
        "{report}"
    );
    assert_eq!(
        git(&fake, &["show", "super-code/1/merged:kept.txt"]),
        "kept\n",
        "what a check command left behind is not part of the validated commit"
    );
}

#[test]
fn a_check_command_is_not_told_the_repository_of_a_hook_that_super_code_runs_under() {
    let asking = VALIDATION.replace(
        "run: grep -q hello out.txt",
        "run: test -z \"$GIT_DIR\" && grep -q hello out.txt",
    );
    let (fake, packets) = started_job(&asking, &[]);
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    fake.stdout_of(&["packets", "merge", "1"]);

    let verified = fake
        .super_code(&["packets", "verify", "1"])
        .env("GIT_DIR", fake.path("elsewhere/.git"))
        .assert()
        .success();

    let report = String::from_utf8_lossy(&verified.get_output().stdout).into_owned();
    assert!(
        report.contains("   M1 pass  run by super-code on the merged tree\n"),
        "{report}"
    );
}
