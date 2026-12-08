//! Tests the worktrees of a job: each orchestrator works in its own copy made
//! from a snapshot of the person's tree, the copies merge into one tree that is
//! verified, and only `apply` changes the person's files.

use std::fs;
use std::path::PathBuf;

use crate::packets::{VALIDATION, confirmed};
use crate::support::{Fake, stderr_of};

pub fn git(fake: &Fake, args: &[&str]) -> String {
    let output = crate::support::test_git()
        .args(args)
        .current_dir(fake.project_file(""))
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "")
        .output()
        .expect("git runs");
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// A started job in a repository with one commit and one file not yet
/// committed; returns each packet's orchestrator run and worktree.
pub fn started() -> (Fake, Vec<(i64, PathBuf)>) {
    started_with(&[])
}

/// As [`started`], with more files of the person's tree in the base.
pub fn started_with(files: &[(&str, &str)]) -> (Fake, Vec<(i64, PathBuf)>) {
    started_job(VALIDATION, files)
}

/// As [`started_with`], with `validation` as the checks of both packets.
pub fn started_job(validation: &str, files: &[(&str, &str)]) -> (Fake, Vec<(i64, PathBuf)>) {
    start_in(confirmed(validation), files)
}

/// As [`started`], with system-1 answering yes to `yes` for each packet.
pub fn started_deciding(yes: &[&str]) -> (Fake, Vec<(i64, PathBuf)>) {
    let fake = crate::packets::written(VALIDATION);
    fake.set("stdout", &crate::packets::answers(yes));
    fake.stdout_of(&["packets", "ready", "1"]);
    start_in(fake, &[])
}

fn start_in(fake: Fake, files: &[(&str, &str)]) -> (Fake, Vec<(i64, PathBuf)>) {
    for (name, text) in files {
        fs::write(fake.project_file(name), text).expect("a file of the base");
    }
    git(&fake, &["init", "-q"]);
    fs::write(fake.project_file("kept.txt"), "kept\n").expect("kept");
    git(&fake, &["add", "kept.txt"]);
    git(&fake, &["commit", "-q", "-m", "base"]);
    fs::write(fake.project_file("draft.txt"), "draft\n").expect("draft");
    let printed = fake.stdout_of(&["packets", "start", "1"]);
    // The fake orchestrators end by themselves; what a test does next must
    // not depend on how soon.
    fake.wait_for_runs_to_end();
    let packets = printed
        .lines()
        .map(|line| {
            let line: serde_json::Value = serde_json::from_str(line).expect("json");
            let run = line["run"].as_i64().expect("run");
            (run, PathBuf::from(line["tree"].as_str().expect("tree")))
        })
        .collect();
    (fake, packets)
}

/// Sets `apply:` in the project's orchestration table.
pub fn set_apply(fake: &Fake, to: &str) {
    let path = fake.config_path("orchestration");
    let table = fs::read_to_string(&path).expect("table");
    assert!(table.contains("apply: commit"), "{table}");
    fs::write(
        &path,
        table.replace("apply: commit", &format!("apply: {to}")),
    )
    .expect("table");
}

/// `super-code` as the orchestrator of packet `packet`, run `run`.
pub fn as_orchestrator(fake: &Fake, packet: &str, run: i64, args: &[&str]) -> assert_cmd::Command {
    let mut command = fake.super_code(args);
    command
        .env(
            "SUPER_CODE_PACKET",
            fake.project_file(&format!(".super-code/jobs/1/{packet}")),
        )
        .env("SUPER_CODE_RUN", run.to_string());
    command
}

/// Writes `text` into out.txt of a packet's worktree and has its orchestrator
/// end the job.
pub fn finish(fake: &Fake, packet: &str, (run, tree): &(i64, PathBuf), text: &str) {
    fs::write(tree.join("out.txt"), text).expect("work");
    as_orchestrator(
        fake,
        packet,
        *run,
        &["check", "fail", "N1", "--reason", "no notes file"],
    )
    .assert()
    .success();
    as_orchestrator(fake, packet, *run, &["check", "done"])
        .assert()
        .success();
}

#[test]
fn each_orchestrator_works_in_its_own_copy_of_the_persons_tree() {
    let (fake, packets) = started();

    let (_, o1) = &packets[0];
    assert!(o1.ends_with("work-super-code/1/o1"), "{}", o1.display());
    assert_eq!(
        fs::read_to_string(o1.join("draft.txt")).expect("draft"),
        "draft\n"
    );
    assert_eq!(
        git(&fake, &["diff", "--cached", "--name-only"]),
        "",
        "the index is untouched"
    );
    assert!(git(&fake, &["status", "--porcelain"]).contains("?? draft.txt\n"));
    assert!(
        !o1.join(".super-code/jobs").exists(),
        "the job folders stay out of the base"
    );
    let branches = git(&fake, &["branch", "--list", "super-code/*"]);
    assert!(branches.contains("super-code/1/o1") && branches.contains("super-code/1/o2"));
    assert!(fake.environment().contains("SUPER_CODE_BASE="));
}

#[test]
fn merge_verify_and_apply_bring_the_work_to_the_person_only_at_the_end() {
    let (fake, packets) = started();
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");

    let merged = fake.stdout_of(&["packets", "merge", "1"]);
    set_apply(&fake, "none");
    let report = fake.stdout_of(&["packets", "verify", "1"]);
    let before = fake.project_file("out.txt").exists();
    let message = git(&fake, &["log", "-1", "--format=%B", "super-code/1/merged"]);
    let parent = git(&fake, &["rev-parse", "super-code/1/merged^"]);
    let base = git(&fake, &["rev-parse", "refs/super-code/1/base"]);
    let person = git(&fake, &["log", "--format=%s"]);
    // Neither on the person's branch nor pushed: the branch is the only copy.
    let refused = fake
        .super_code(&["packets", "remove", "1"])
        .assert()
        .code(1);
    assert!(
        crate::support::stderr_of(refused.get_output()).contains(
            "its result exists only on the branch super-code/1/merged: it was neither committed onto your branch nor pushed, so removing would lose it; `super-code packets remove 1 --force` removes it anyway"
        )
    );
    let applied = fake.stdout_of(&["packets", "apply", "1"]);
    let removed = fake.stdout_of(&["packets", "remove", "1"]);

    assert!(merged.starts_with("merged job=1 tree=") && merged.ends_with("packets=o1,o2\n"));
    assert!(
        report
            .contains("o1 \"Hello file\": done_with_shortfalls. Pattern freehand; workers: none."),
        "{report}"
    );
    assert!(
        report.contains(
            "   M1 pass  run by super-code on the merged tree\n   N1 not met: no notes file\n"
        ),
        "{report}"
    );
    assert!(
        report.contains("Outside super-code: none seen.\nCommitted: "),
        "{report}"
    );
    assert!(
        report
            .contains(" on super-code/1/merged.\nNew files: out.txt.\n\nClean-up of job 1, from "),
        "{report}"
    );
    assert!(
        report.contains(
            "Not applied: config-orchestration.yaml says `apply: none`, so the result stays on the branch super-code/1/merged.\n"
        ),
        "{report}"
    );
    assert_eq!(
        message,
        "Write out.txt.\n\nValidated by super-code, job 1: every must passes on the merged tree.\n\n\
         o1 \"Hello file\": 1/1 musts proved by command, 0 by the orchestrator's word.\n  \
         N1 not met: no notes file\n\n\
         o2 \"Notes\": 1/1 musts proved by command, 0 by the orchestrator's word.\n  \
         N1 not met: no notes file\n\nNew files: out.txt.\n\n"
    );
    assert_eq!(parent, base, "one commit holds the whole validated change");
    assert_eq!(person, "base\n", "the person's branch is untouched");
    assert!(!before, "nothing reaches the person's tree before apply");
    assert_eq!(applied, "applied job=1 files=1\n");
    assert_eq!(
        fs::read_to_string(fake.project_file("out.txt")).expect("out"),
        "hello\n"
    );
    assert_eq!(removed, "removed job=1 worktrees=3 branches=3\n");
    assert_eq!(git(&fake, &["branch", "--list", "super-code/*"]), "");
}

#[test]
fn a_conflict_stops_the_merge_until_it_is_resolved() {
    let (fake, packets) = started();
    finish(&fake, "o1", &packets[0], "hello one\n");
    finish(&fake, "o2", &packets[1], "hello two\n");

    let conflict = fake.super_code(&["packets", "merge", "1"]).assert().code(1);
    let output = conflict.get_output();
    assert_eq!(String::from_utf8_lossy(&output.stdout), "out.txt\n");
    assert!(stderr_of(output).contains("merging o2 conflicts in the files above"));
    let merged_tree = packets[0].1.parent().expect("job folder").join("merged");
    let still = fake
        .super_code(&["packets", "merge", "1", "--continue"])
        .assert()
        .code(1);
    assert!(stderr_of(still.get_output()).contains("still hold conflict markers"));
    fs::write(merged_tree.join("out.txt"), "hello both\n").expect("resolve");
    let merged = fake.stdout_of(&["packets", "merge", "1", "--continue"]);

    assert!(merged.ends_with("packets=o1,o2\n"), "{merged}");
    fs::write(merged_tree.join("out.txt"), "nope\n").expect("break");
    let failed = fake
        .super_code(&["packets", "verify", "1"])
        .assert()
        .code(1);
    let report = String::from_utf8_lossy(&failed.get_output().stdout).into_owned();
    assert!(
        report
            .starts_with("A must fails on the merged tree: o1 M1, o2 M1. Nothing is committed.\n"),
        "{report}"
    );
    assert!(
        report.contains("M1 FAIL on the merged tree (passed in o1's tree): exit 1 (expected 0)"),
        "{report}"
    );
    let refused = fake.super_code(&["packets", "apply", "1"]).assert().code(1);
    assert!(stderr_of(refused.get_output()).contains("run `super-code packets verify 1` first"));
}

#[test]
fn a_parallel_writer_gets_its_own_worktree_and_merges_back() {
    let (fake, packets) = started();
    let (run, tree) = &packets[0];

    let new = as_orchestrator(&fake, "o1", *run, &["tree", "new", "--label", "docs"])
        .assert()
        .success();
    let path = PathBuf::from(String::from_utf8_lossy(&new.get_output().stdout).trim());
    fs::write(path.join("notes.md"), "out.txt\n").expect("work");
    let merged = as_orchestrator(
        &fake,
        "o1",
        *run,
        &["tree", "merge", path.to_str().expect("utf8")],
    )
    .assert()
    .success();

    assert!(
        path.ends_with("work-super-code/1/o1-w1"),
        "{}",
        path.display()
    );
    assert_eq!(
        String::from_utf8_lossy(&merged.get_output().stdout),
        "merged super-code/1/o1-w1\n"
    );
    assert_eq!(
        fs::read_to_string(tree.join("notes.md")).expect("merged"),
        "out.txt\n"
    );
}

#[test]
fn a_second_writer_in_one_worktree_is_refused() {
    let (fake, packets) = started();
    let (run, tree) = &packets[0];
    fake.set("sleep", "900");
    let packet = fake.project_file(".super-code/jobs/1/o1");
    let tree_text = tree.to_str().expect("utf8");
    let mut command = std::process::Command::new(assert_cmd::cargo::cargo_bin("super-code"));
    let mut first = command
        .args(["run", "--purpose", "freehand", "--cwd", tree_text, "work"])
        .current_dir(fake.project_file(""))
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", fake.path("bin").display()),
        )
        .env("FAKE_STATE", fake.path("state"))
        .env("SUPER_CODE_STORE", fake.path("store"))
        .env("SUPER_CODE_PACKET", &packet)
        .env("SUPER_CODE_RUN", run.to_string())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("first writer");
    let started = std::time::Instant::now();
    while !fake
        .stdout_of(&["watch", "--once"])
        .contains("purpose=freehand")
    {
        assert!(
            started.elapsed().as_secs() < 300,
            "the first writer never ran"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }

    let second = as_orchestrator(
        &fake,
        "o1",
        *run,
        &["run", "--purpose", "freehand", "--cwd", tree_text, "more"],
    )
    .assert()
    .code(1);

    first.kill().expect("kill");
    first.wait().expect("wait");
    assert!(stderr_of(second.get_output()).contains("give each parallel writer its own worktree"));
}

#[test]
fn a_hook_that_refuses_the_commit_fails_verify_and_commits_nothing() {
    let (fake, packets) = started();
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    fake.stdout_of(&["packets", "merge", "1"]);
    let hook = fake.project_file(".git/hooks/pre-commit");
    fs::write(
        &hook,
        "#!/bin/sh\necho 'lint: out.txt is not allowed'\nexit 1\n",
    )
    .expect("hook");
    let mut permissions = fs::metadata(&hook).expect("hook").permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
    fs::set_permissions(&hook, permissions).expect("executable");
    let head = git(&fake, &["rev-parse", "super-code/1/merged"]);

    let refused = fake
        .super_code(&["packets", "verify", "1"])
        .assert()
        .code(1);
    let apply = fake.super_code(&["packets", "apply", "1"]).assert().code(1);
    fs::remove_file(&hook).expect("fix");
    let report = fake.stdout_of(&["packets", "verify", "1"]);

    let said = stderr_of(refused.get_output());
    assert!(
        said.contains("the repository's hooks refused the commit"),
        "{said}"
    );
    assert!(said.contains("lint: out.txt is not allowed"), "{said}");
    assert!(stderr_of(apply.get_output()).contains("verify 1` first"));
    assert!(report.contains("Committed: "), "{report}");
    assert_ne!(git(&fake, &["rev-parse", "super-code/1/merged"]), head);
}

#[test]
fn a_hook_that_rewrites_a_file_has_it_added_and_the_commit_made_once_more() {
    let (fake, packets) = started();
    finish(&fake, "o1", &packets[0], "hello");
    finish(&fake, "o2", &packets[1], "hello");
    fake.stdout_of(&["packets", "merge", "1"]);
    let hook = fake.project_file(".git/hooks/pre-commit");
    let fixer = "#!/bin/sh\n[ \"$(tail -c 1 out.txt)\" = \"\" ] && exit 0\necho >> out.txt\necho 'fixed end of out.txt'\nexit 1\n";
    fs::write(&hook, fixer).expect("hook");
    let mut permissions = fs::metadata(&hook).expect("hook").permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
    fs::set_permissions(&hook, permissions).expect("executable");

    let report = fake.stdout_of(&["packets", "verify", "1"]);

    assert!(
        report.contains(" A hook rewrote out.txt and they were added."),
        "{report}"
    );
    let committed = git(&fake, &["show", "super-code/1/merged:out.txt"]);
    assert_eq!(committed, "hello\n");
}

#[test]
fn a_folder_without_git_is_refused_at_start() {
    let fake = confirmed(VALIDATION);

    let refused = fake.super_code(&["packets", "start", "1"]).assert().code(1);

    let said = stderr_of(refused.get_output());
    assert!(
        said.contains("is not a git repository; a job needs git"),
        "{said}"
    );
}

#[test]
fn wait_and_merge_wait_for_a_run_that_outlives_check_done() {
    let (fake, packets) = started();
    let (run, tree) = &packets[0];
    fake.set("sleep", "900");
    let mut late = std::process::Command::new(assert_cmd::cargo::cargo_bin("super-code"))
        .args(["run", "--purpose", "freehand", "--cwd"])
        .arg(tree)
        .arg("late work")
        .current_dir(fake.project_file(""))
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", fake.path("bin").display()),
        )
        .env("FAKE_STATE", fake.path("state"))
        .env("SUPER_CODE_STORE", fake.path("store"))
        .env(
            "SUPER_CODE_PACKET",
            fake.project_file(".super-code/jobs/1/o1"),
        )
        .env("SUPER_CODE_RUN", run.to_string())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("late worker");
    let started = std::time::Instant::now();
    while !fake
        .stdout_of(&["watch", "--once"])
        .contains("purpose=freehand")
    {
        assert!(started.elapsed().as_secs() < 300, "the late run never ran");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");

    let waited = fake
        .super_code(&["packets", "wait", "1", "--timeout", "1"])
        .assert()
        .code(1);
    let merged = fake.super_code(&["packets", "merge", "1"]).assert().code(1);

    late.kill().expect("kill");
    late.wait().expect("wait");
    assert!(
        stderr_of(waited.get_output()).contains("still at work after the timeout: o1"),
        "{}",
        stderr_of(waited.get_output())
    );
    assert!(stderr_of(merged.get_output()).contains("o1 still at work"));
}

#[test]
fn cache_output_of_a_worker_is_left_out_of_the_merge_and_listed() {
    let (fake, packets) = started();
    fs::create_dir_all(packets[0].1.join("__pycache__")).expect("cache folder");
    fs::write(packets[0].1.join("__pycache__/out.cpython-314.pyc"), "x").expect("cache");
    fs::write(packets[0].1.join("tool.py"), "print('hello')\n").expect("new work");
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");

    let merged = fake.stdout_of(&["packets", "merge", "1"]);
    let report = fake.stdout_of(&["packets", "verify", "1"]);

    assert!(
        merged.ends_with("left_out packet=o1 file=__pycache__/out.cpython-314.pyc\n"),
        "{merged}"
    );
    let files = git(
        &fake,
        &["ls-tree", "-r", "--name-only", "super-code/1/merged"],
    );
    assert!(
        files.contains("tool.py") && !files.contains("__pycache__"),
        "{files}"
    );
    assert!(
        report.contains(
            "New files: out.txt, tool.py.\nNew files left out: __pycache__/out.cpython-314.pyc.\n"
        ),
        "{report}"
    );
}

#[test]
fn a_recommended_critic_that_never_ran_is_named_in_the_report_not_enforced() {
    let (fake, packets) = started_deciding(&["hard_to_judge"]);
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    fake.stdout_of(&["packets", "merge", "1"]);
    set_apply(&fake, "none");

    let report = fake.stdout_of(&["packets", "verify", "1"]);

    assert!(
        report.contains("o1 \"Hello file\": done_with_shortfalls. Pattern freehand+critic; workers: none; not run: critic (purpose critic)."),
        "{report}"
    );
}
