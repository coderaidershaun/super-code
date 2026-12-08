//! Tests what the base snapshot and the worktree commits hold, to support jobs in real
//! repositories so that a tracked file an ignore rule matches, and a file whose name is
//! not ASCII, are neither lost from the job's branch nor a fault of the workflow.

use std::fs;

use crate::packets::{VALIDATION, confirmed};
use crate::trees::{finish, git, started};

#[test]
fn a_tracked_file_that_an_ignore_rule_matches_stays_in_the_base() {
    let fake = confirmed(VALIDATION);
    git(&fake, &["init", "-q"]);
    fs::write(fake.project_file(".gitignore"), "local.cfg\n").expect("ignore");
    fs::write(fake.project_file("local.cfg"), "kept\n").expect("tracked");
    fs::write(fake.project_file("staged.cfg"), "staged\n").expect("staged");
    git(&fake, &["add", "-f", ".gitignore", "local.cfg"]);
    git(&fake, &["commit", "-q", "-m", "base"]);
    fs::write(fake.project_file(".gitignore"), "local.cfg\nstaged.cfg\n").expect("ignore");
    git(&fake, &["add", "-f", "staged.cfg"]);
    fs::write(fake.project_file("local.cfg"), "edited\n").expect("edit");
    let index_before = git(&fake, &["diff", "--cached", "--name-only"]);

    fake.stdout_of(&["packets", "start", "1"]);
    fake.wait_for_runs_to_end();

    let base = git(
        &fake,
        &["ls-tree", "-r", "--name-only", "refs/super-code/1/base"],
    );
    assert!(
        base.contains("local.cfg\n") && base.contains("staged.cfg\n"),
        "{base}"
    );
    assert_eq!(
        git(&fake, &["show", "refs/super-code/1/base:local.cfg"]),
        "edited\n",
        "the base holds the working tree's text"
    );
    assert_eq!(
        git(
            &fake,
            &[
                "diff",
                "--name-status",
                "HEAD",
                "refs/super-code/1/base",
                "--",
                "local.cfg"
            ]
        ),
        "M\tlocal.cfg\n",
        "the base does not delete what the person's branch tracks"
    );
    assert_eq!(
        git(&fake, &["diff", "--cached", "--name-only"]),
        index_before,
        "the person's index is untouched"
    );
}

#[test]
fn a_new_file_whose_name_is_not_ascii_is_merged_like_any_other() {
    let (fake, packets) = started();
    fs::write(packets[0].1.join("café notes.txt"), "hello\n").expect("new work");
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");

    let merged = fake.stdout_of(&["packets", "merge", "1"]);
    let report = fake.stdout_of(&["packets", "verify", "1"]);

    assert!(merged.ends_with("packets=o1,o2\n"), "{merged}");
    assert!(
        report.contains("New files: café notes.txt, out.txt.\n"),
        "{report}"
    );
    assert_eq!(
        git(&fake, &["show", "super-code/1/merged:café notes.txt"]),
        "hello\n"
    );
}
