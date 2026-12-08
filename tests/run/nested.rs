//! Tests a job whose project is a folder inside a larger repository, to support
//! monorepos so that the checks run in the same folder in every tree, and work a
//! writer leaves anywhere in the repository reaches the merge.

use std::fs;
use std::path::PathBuf;

use crate::packets::{VALIDATION, confirmed};
use crate::trees::{finish, git};

/// Removes the worktrees of a job, which sit beside the test's own folder.
struct Trees(PathBuf);

impl Drop for Trees {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_project_inside_a_larger_repository_is_checked_and_merged_in_its_own_folder() {
    let fake = confirmed(VALIDATION);
    let top = fake.path("");
    fs::write(
        top.join(".gitignore"),
        "/bin/\n/state/\n/store/\n/codex-home/\n",
    )
    .expect("ignore");
    fs::write(top.join("shared.txt"), "shared\n").expect("a file outside the project");
    git(&fake, &["init", "-q", top.to_str().expect("utf8")]);
    git(&fake, &["-C", "..", "add", "-A"]);
    git(&fake, &["-C", "..", "commit", "-q", "-m", "base"]);

    let printed = fake.stdout_of(&["packets", "start", "1"]);
    fake.wait_for_runs_to_end();
    let packets: Vec<(i64, PathBuf)> = printed
        .lines()
        .map(|line| {
            let line: serde_json::Value = serde_json::from_str(line).expect("json");
            let run = line["run"].as_i64().expect("run");
            (run, PathBuf::from(line["tree"].as_str().expect("tree")))
        })
        .collect();
    let worktree = packets[0].1.parent().expect("o1").to_path_buf();
    let _trees = Trees(
        worktree
            .parent()
            .and_then(|job| job.parent())
            .expect("root")
            .to_path_buf(),
    );
    assert!(
        packets[0].1.ends_with("1/o1/work"),
        "{}",
        packets[0].1.display()
    );
    fs::write(worktree.join("beside.txt"), "new\n").expect("new work outside the project");
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");

    fake.stdout_of(&["packets", "merge", "1"]);
    let report = fake.stdout_of(&["packets", "verify", "1"]);

    assert!(
        report.contains("   M1 pass  run by super-code on the merged tree\n"),
        "{report}"
    );
    let files = git(
        &fake,
        &[
            "ls-tree",
            "-r",
            "--full-tree",
            "--name-only",
            "super-code/1/merged",
        ],
    );
    assert!(
        files.contains("work/out.txt\n") && files.contains("beside.txt\n"),
        "{files}"
    );
}
