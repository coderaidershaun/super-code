//! Tests the edges of a job's worktrees — two writers asked for at once, a stray file
//! beside the worktrees, a merge asked for after the validated commit — to support
//! commands an agent may run in any order so that none of them loses work or halts
//! the workflow for a reason that is not a fault.

use std::fs;

use crate::support::stderr_of;
use crate::trees::{as_orchestrator, finish, git, started};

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
    let applied = fake.stdout_of(&["packets", "apply", "1"]);

    assert!(
        stderr_of(again.get_output()).contains("it is verified and committed already"),
        "{}",
        stderr_of(again.get_output())
    );
    assert_eq!(git(&fake, &["rev-parse", "super-code/1/merged"]), tip);
    assert_eq!(applied, "applied job=1 files=1\n");
}
