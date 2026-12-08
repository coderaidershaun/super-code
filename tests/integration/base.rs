//! Provides the tests of what a job's commits hold — the base snapshot of the
//! person's tree, the commit the repository's hooks allow or rewrite, a project
//! inside a larger repository — to support jobs in real repositories so that no
//! tracked file is lost and nothing a check left behind is committed.

use std::fs;
use std::path::PathBuf;

use crate::support::job::{VALIDATION, finish, git, hook, packets_of, ready, started};
use crate::support::stderr_of;

#[test]
fn the_validated_commit_holds_the_persons_tree_and_the_hooks_say_and_nothing_a_check_left() {
    // The base keeps a tracked file an ignore rule matches, and leaves the index as it was.
    let fake = ready(VALIDATION);
    git(&fake, &["init", "-q"]);
    fs::write(fake.project_file(".gitignore"), "local.cfg\n").expect("ignore");
    fs::write(fake.project_file("local.cfg"), "kept\n").expect("tracked");
    fs::write(fake.project_file("staged.cfg"), "staged\n").expect("staged");
    git(&fake, &["add", "-f", ".gitignore", "local.cfg"]);
    git(&fake, &["commit", "-q", "-m", "base"]);
    fs::write(fake.project_file(".gitignore"), "local.cfg\nstaged.cfg\n").expect("ignore");
    git(&fake, &["add", "-f", "staged.cfg"]);
    fs::write(fake.project_file("local.cfg"), "edited\n").expect("edit");
    let index = git(&fake, &["diff", "--cached", "--name-only"]);
    fake.stdout_of(&["packets", "start", "1"]);
    fake.wait_for_runs_to_end();
    let base = git(
        &fake,
        &["ls-tree", "-r", "--name-only", "refs/super-code/1/base"],
    );
    assert!(
        base.contains("local.cfg\n") && base.contains("staged.cfg\n"),
        "the base: {base}"
    );
    assert_eq!(
        git(&fake, &["show", "refs/super-code/1/base:local.cfg"]),
        "edited\n",
        "the working tree's text"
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
        index,
        "the person's index is untouched"
    );

    // A hook that refuses the commit fails verify; once it allows it, verify commits.
    let (fake, packets) = started(VALIDATION, &[]);
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    fake.stdout_of(&["packets", "merge", "1"]);
    let refusing = hook(
        &fake,
        "#!/bin/sh\necho 'lint: out.txt is not allowed'\nexit 1\n",
    );
    let head = git(&fake, &["rev-parse", "super-code/1/merged"]);
    let refused = fake.refused(&["packets", "verify", "1"], 1);
    assert!(
        refused.contains("the repository's hooks refused the commit")
            && refused.contains("lint: out.txt is not allowed"),
        "verify under a refusing hook: {refused}"
    );
    assert!(
        fake.refused(&["packets", "apply", "1"], 1)
            .contains("verify 1` first"),
        "apply after a refusal"
    );
    fs::remove_file(&refusing).expect("fix");
    assert!(
        fake.stdout_of(&["packets", "verify", "1"])
            .contains("Committed: "),
        "verify once the hook allows it"
    );
    assert_ne!(
        git(&fake, &["rev-parse", "super-code/1/merged"]),
        head,
        "the commit is made"
    );

    // A hook that rewrites a file has it added, and nothing a check left is committed;
    // a check is not told the repository of a hook super-code runs under.
    let checking = VALIDATION.replace(
        "run: grep -q hello out.txt",
        "run: test -z \"$GIT_DIR\" && { case \"$PWD\" in */merged) echo left >> kept.txt ;; esac; grep -q hello out.txt; }",
    );
    let (fake, packets) = started(&checking, &[]);
    finish(&fake, "o1", &packets[0], "hello");
    finish(&fake, "o2", &packets[1], "hello");
    fake.stdout_of(&["packets", "merge", "1"]);
    hook(
        &fake,
        "#!/bin/sh\n[ \"$(tail -c 1 out.txt)\" = \"\" ] && exit 0\necho >> out.txt\necho 'fixed end of out.txt'\nexit 1\n",
    );
    let verified = fake
        .super_code(&["packets", "verify", "1"])
        .env("GIT_DIR", fake.path("elsewhere/.git"))
        .output()
        .expect("verify");
    let report = String::from_utf8_lossy(&verified.stdout);
    assert!(
        report.contains(" A hook rewrote out.txt and they were added.")
            && report.contains("   M1 pass  run by super-code on the merged tree\n"),
        "verify under a rewriting hook:\n{report}{}",
        stderr_of(&verified)
    );
    assert_eq!(
        git(&fake, &["show", "super-code/1/merged:out.txt"]),
        "hello\n",
        "the hook's rewrite is committed"
    );
    assert_eq!(
        git(&fake, &["show", "super-code/1/merged:kept.txt"]),
        "kept\n",
        "what a check command left behind is not part of the validated commit"
    );

    // A project inside a larger repository is checked and merged in its own folder.
    let fake = ready(VALIDATION);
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
    let packets = packets_of(&fake.stdout_of(&["packets", "start", "1"]));
    fake.wait_for_runs_to_end();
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
        "a nested worktree: {}",
        packets[0].1.display()
    );
    fs::write(worktree.join("beside.txt"), "new\n").expect("new work outside the project");
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    fake.stdout_of(&["packets", "merge", "1"]);
    let report = fake.stdout_of(&["packets", "verify", "1"]);
    assert!(
        report.contains("   M1 pass  run by super-code on the merged tree\n"),
        "a nested check:\n{report}"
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
        "a nested merge: {files}"
    );
}

/// Removes the worktrees of a nested job, which sit beside the test's own folder.
struct Trees(PathBuf);

impl Drop for Trees {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
