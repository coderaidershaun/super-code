//! Provides delivery scenarios against real Git repositories and an isolated gh,
//! to support safe delivery so that only a checked result leaves the job.

mod first;

use std::fs;
use std::path::Path;

use crate::support::job::{
    VALIDATION, as_orchestrator, edit_table, git, merged, ready, started, with_remote,
};
use crate::support::{Fake, assert_has, rejected, stdout};

const RESULT: &str = "super-code/1/result";
const VERIFY: &[&str] = &["packets", "verify", "1"];
const MERGE: &[&str] = &["packets", "finish", "1", "merge"];
const PR: &[&str] = &["packets", "finish", "1", "pr"];
const PR_MERGE: &[&str] = &["packets", "finish", "1", "pr-merge"];
const REMOTE: &str = "ls-remote --heads origin";

fn status(fake: &Fake, expected: &str) {
    let statuses = fake.query::<String>("SELECT status FROM job WHERE id='1'");
    assert_eq!(statuses, [expected]);
}

#[test]
fn first_merge_preserves_ignored_staged_and_unstaged_files() {
    let validation = VALIDATION.replace(
        "grep -q hello out.txt",
        r#"test "$(sh greet.sh Sam)" = 'hello Sam'"#,
    );
    let fake = ready(&validation);
    fake.write("private", "draft");
    let packets = fake.start_job();
    let script = "# Greet one person.\necho \"hello $1\"\n";
    fake.merge_work(&packets, "greet.sh", script);

    // A change for the next job must not auto-apply this one.
    edit_table(&fake, &[("apply: ask", "apply: commit")]);
    let report = fake.packets("verify");
    let choice = "How would you like to finish job 1?";
    assert_has(&report, &[choice, "pr ", "pr-merge ", "merge ", "keep "]);
    fake.packets("wait");
    status(&fake, "awaiting_delivery");
    rejected(
        as_orchestrator(&fake, "o1", packets[0].0, MERGE),
        "only the lead",
    );
    let folder = fs::File::open(fake.job_file("")).unwrap();
    folder.try_lock().unwrap();
    fake.rejects(MERGE, "cannot lock the job folder");
    drop(folder);

    let other_job = fs::File::open(fake.work()).unwrap();
    other_job.try_lock().unwrap();
    fake.rejects(MERGE, "another job is using the checkout");
    drop(other_job);
    status(&fake, "awaiting_delivery");

    assert!(!fake.project_file("greet.sh").exists());
    let refs = fake.git("for-each-ref --format=%(refname) refs/heads");
    assert_eq!(refs, "refs/heads/super-code/1/result\n");
    assert_eq!(
        fake.git("ls-tree -r --name-only super-code/1/result"),
        "greet.sh\n"
    );
    assert_eq!(fake.git("log super-code/1/result -- private"), "");
    fake.assert_no_trees();
    fake.rejects(&["packets", "remove", "1"], "discard");
    assert!(fake.deliver("keep").contains(RESULT));
    status(&fake, "finished");
    let repeated = fake.stdout_of(&["clean", "1"]);
    assert!(repeated.contains("Kept super-code/1/result") && !repeated.contains("How would you"));
    fake.rejects(PR, "set up origin");
    fake.write(".gitignore", "greet.sh\n");
    fake.write("greet.sh", "local");
    fake.rejects(MERGE, "already exists");
    assert_eq!(fake.read("greet.sh"), "local");
    fs::remove_file(fake.project_file("greet.sh")).unwrap();

    fake.git("add private");
    fake.write("private", "unstaged");
    let merged = fake.deliver("merge");
    assert_eq!(fake.deliver("merge"), merged);
    assert_eq!(fake.git("show :private"), "draft");
    assert_eq!(fake.read("private"), "unstaged");
    assert_eq!(fake.git("log main -- private"), "");
    assert_eq!(fake.git("branch --list"), "* main\n");
    // A branch recreated after delivery belongs to the person.
    fake.git("branch super-code/1/result main");
    assert_eq!(fake.deliver("merge"), merged);
    fake.stdout_of(&["packets", "remove", "1", "--force"]);
    assert_eq!(
        fake.git("rev-parse super-code/1/result"),
        fake.git("rev-parse main")
    );
    assert_cmd::Command::new("sh")
        .arg(fake.project_file("greet.sh"))
        .arg("Ada")
        .assert()
        .success()
        .stdout("hello Ada\n");
    fake.assert_no_trees();
}

#[test]
fn cleanup_removes_writers_preserves_unrelated_trees_and_waits_for_late_edits() {
    let (fake, packets) = started(VALIDATION, &[]);
    let run = |args: &[&str]| as_orchestrator(&fake, "o1", packets[0].0, args);
    let writer = stdout(run(&["tree", "new"]));
    let path = writer.trim();
    fs::write(Path::new(path).join("writer"), "ok").unwrap();
    rejected(run(&["check", "done"]), "super-code tree merge");
    fs::write(Path::new(path).join("temporary.pyc"), "cache").unwrap();
    git(&fake, &["-C", path, "add", "-A"]);
    run(&["tree", "merge", path]).assert().success();

    fake.git("worktree add -qb super-code/1/other ../work-super-code/1/other HEAD");
    let draft = "../work-super-code/1/other/draft";
    fake.write(draft, "mine");
    fake.merge_work(&packets, "out.txt", "hello\n");
    let late = packets[0].1.join("late.md");
    fs::write(&late, "late edit").unwrap();
    let refusal = "new work on refs/heads/super-code/1/o1";
    fake.rejects(VERIFY, refusal);
    let failed = || {
        assert_has(
            &fake.stdout_of(&["watch", "--once"]),
            &["status=delivery_failed", refusal, "super-code clean 1"],
        );
    };
    failed();
    fake.rejects(&["clean", "1"], refusal);
    failed();
    assert_eq!(fs::read_to_string(&late).unwrap(), "late edit");
    assert_eq!(fake.git("show super-code/1/result:writer"), "ok");
    let files = fake.git("ls-tree -r --name-only super-code/1/result");
    assert!(!files.lines().any(|path| path == "temporary.pyc"));
    fs::remove_file(late).unwrap();
    for expected in [
        "Removed 4 temporary worktree(s)",
        "Ready on super-code/1/result",
    ] {
        let calls = fake.calls();
        assert_has(&fake.stdout_of(&["clean", "1"]), &[expected]);
        assert_eq!(calls, fake.calls(), "resume without additional agents");
    }
    assert_eq!(
        fake.query::<String>("SELECT status FROM clean_step WHERE step='prepare-error'"),
        ["resolved"]
    );
    assert_eq!(fake.git("worktree list").lines().count(), 2);
    assert!(!Path::new(path).exists());
    assert_eq!(fake.read(draft), "mine");
    let refs = fake.git("for-each-ref --format=%(refname:short) refs/heads/super-code");
    assert_eq!(refs, "super-code/1/other\nsuper-code/1/result\n");
}

#[test]
fn verification_rejects_a_result_that_depends_on_private_files() {
    let validation = VALIDATION.replace(
        "grep -q hello out.txt",
        "grep -q hello out.txt && test -f draft.txt",
    );
    let fake = merged(&validation, &[]);
    fake.rejects(VERIFY, "failed checks without private working files");
    assert_has(
        &fake.stdout_of(&["watch", "--once"]),
        &[
            "job=1 status=delivery_failed",
            "failed checks without private working files",
            "super-code clean 1",
        ],
    );
    assert_eq!(fake.git("show super-code/1/merged:out.txt"), "hello\n");
    assert_eq!(fake.git("branch --list super-code/1/result"), "");
    assert_eq!(fake.git("worktree list").lines().count(), 4);
}

#[test]
fn delivery_rechecks_main_and_refuses_a_moved_result() {
    let fake = merged(VALIDATION, &[]);
    fake.packets("verify");
    let checked = fake.git("rev-parse super-code/1/result");
    fake.git("update-ref refs/heads/super-code/1/result main");
    fake.rejects(MERGE, "moved or is missing");
    assert!(!fake.project_file("out.txt").exists());
    fake.git(&format!(
        "update-ref refs/heads/super-code/1/result {checked}"
    ));
    fake.commit("new", "user change", "New change");
    fake.git("switch -qc topic");
    fake.deliver("merge");
    assert_eq!(fake.git("branch --show-current"), "topic\n");
    assert_eq!(fake.git("show main:out.txt"), "hello\n");
    assert_eq!(fake.git("show main:new"), "user change");
    assert_eq!(fake.git("branch --list super-code/1/result"), "");
    assert!(!fake.project_file("out.txt").exists());
    fake.assert_no_trees();
}

/// Simulate only GitHub's API. Push and deletion use a real bare repository,
/// including the branch checks, hooks, and lease on deletion.
const GH: &str = r#"#!/bin/sh
set -eu
test "$GH_PROMPT_DISABLED" = 1
test "$GH_REPO" = github.com/example/test
log=$FAKE_STATE/gh-log
echo "$*" >> "$log"
state=$FAKE_STATE/pr
url=https://github.com/example/test/pull/1
if [ -f "$FAKE_STATE/elsewhere" ]; then url=https://github.com/other/test/pull/1; fi
sha=$(git rev-parse super-code/1/result)
view() {
  printf '{"state":"%s","url":"%s","headRefOid":"%s","baseRefName":"main","isCrossRepository":false}' "$(cat "$state")" "$url" "$sha"
}
case "$1 $2" in
  "repo view")
    echo '{"mergeCommitAllowed":false,"squashMergeAllowed":true,"rebaseMergeAllowed":false}' ;;
  "pr list")
    printf '['
    if [ -f "$state" ]; then view; fi
    printf ']\n' ;;
  "pr create")
    test ! -f "$state"
    test "$3 $4 $5" = "--base main --head"
    test "$(git ls-remote --refs origin "refs/heads/$6" | cut -f1)" = "$sha"
    echo OPEN > "$state"
    echo "$url"
    if [ -f "$FAKE_STATE/lost" ]; then exit 1; fi ;;
  "pr view")
    test "$3" = "$url"
    view ;;
  "pr merge")
    test "$3 $4 $5 $6" = "$url --squash --match-head-commit $sha"
    if [ ! -f "$FAKE_STATE/queued" ]; then
        git -C "$FAKE_STATE/../remote.git" update-ref refs/heads/main "$sha"
        echo MERGED > "$state"
    fi ;;
  *) exit 71 ;;
esac
"#;

fn github() -> Fake {
    let fake = merged(VALIDATION, &[]);
    with_remote(&fake);
    fake.git("push -q origin main");
    // Only URL discovery sees the GitHub address. Pushes go to the local bare repository.
    fake.install_script(
        "git",
        r#"#!/bin/sh
case "$*" in
  *"remote get-url "*"--all origin")
    if [ ! -f "$FAKE_STATE/local" ]; then
        echo git@github.com:example/test.git
        exit 0
    fi ;;
esac
PATH=/usr/bin:/bin
exec git "$@"
"#,
    );
    fake.install_script("gh", GH);
    fake
}

#[test]
fn pr_creation_and_merge_are_retryable_and_publish_no_private_snapshot() {
    let fake = github();
    let before = fake.git(REMOTE);
    fake.packets("verify");
    assert_eq!(fake.git(REMOTE), before);
    assert!(!fake.path("state/gh-log").exists());
    let checked = fake.git("rev-parse super-code/1/result");
    let checked = checked.trim();
    fake.set("local", "no GitHub identity");
    fake.rejects(PR, "GitHub HTTPS or SSH remote");
    assert!(!fake.path("state/gh-log").exists());
    fs::remove_file(fake.path("state/local")).unwrap();
    fake.set("lost", "simulate a lost response");
    fake.rejects(PR, "gh pr create failed");
    status(&fake, "awaiting_delivery");
    let report = fake.stdout_of(&["clean", "1"]);
    assert_has(&report, &[&format!("Pushed {}", &checked[..10])]);
    let open = fake.deliver("pr");
    assert!(open.contains("https://github.com/example/test/pull/1"));
    assert_eq!(fake.deliver("pr"), open);
    status(&fake, "finished");
    let history = fake.git("-C ../remote.git log --all -- draft.txt .super-code");
    assert_eq!(history, "", "private snapshot in published history");
    assert_eq!(fake.git(REMOTE).lines().count(), 2);
    for (flag, reason) in [
        ("elsewhere", "no longer matches"),
        ("queued", "still open or queued"),
    ] {
        fake.set(flag, "");
        fake.rejects(PR_MERGE, reason);
        assert_eq!(fake.git("rev-parse super-code/1/result").trim(), checked);
        fs::remove_file(fake.path("state").join(flag)).unwrap();
    }
    let report = fake.deliver("pr-merge");
    assert!(report.contains("Merged into main on GitHub"), "{report}");
    assert_eq!(fake.deliver("pr-merge"), report);
    let calls = fake.read_state("gh-log");
    assert_eq!(calls.matches("pr create ").count(), 1, "{calls}");
    assert_eq!(calls.matches("pr merge ").count(), 2, "{calls}");
    assert_eq!(fake.git(REMOTE), format!("{checked}\trefs/heads/main\n"));
    assert_eq!(fake.git("branch --list super-code/1/result"), "");
    fake.assert_no_trees();
}

#[test]
fn unpushed_user_history_and_a_different_remote_head_block_publication() {
    let fake = github();
    fake.commit("mine", "private", "Local commit");
    fake.packets("verify");
    let result = fake.git("rev-parse super-code/1/result");
    let blocked = |reason: &str| {
        let before = fake.git(REMOTE);
        fake.rejects(PR_MERGE, reason);
        assert_eq!(fake.git(REMOTE), before);
        assert_eq!(fake.git("rev-parse super-code/1/result"), result);
    };
    blocked("unrelated local history");
    fake.git(&format!(
        "push -q origin HEAD^:refs/heads/super-code/1-{}",
        &result[..12]
    ));
    blocked("remote job branch has moved");
    fake.assert_no_trees();
}
