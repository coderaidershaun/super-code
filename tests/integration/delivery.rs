//! Provides delivery scenarios against real repositories and an isolated gh,
//! to support safe completion so that only a checked result leaves the job.

use std::fs;

use crate::support::Fake;
use crate::support::job::{
    CONFIG, VALIDATION, as_orchestrator, edit_table, finish, finish_in, git, merged, packets_of,
    ready, started, with_remote,
};
use crate::support::streams::claude_stream;

const RESULT: &str = "super-code/1/result";

fn verify(fake: &Fake) -> String {
    fake.stdout_of(&["packets", "verify", "1"])
}

fn deliver(fake: &Fake, choice: &str) -> String {
    fake.stdout_of(&["packets", "finish", "1", choice])
}

fn no_trees(fake: &Fake) {
    assert_eq!(git(fake, &["worktree", "list"]).lines().count(), 1);
    assert_eq!(git(fake, &["for-each-ref", "refs/super-code"]), "");
    assert!(!fake.path("work-super-code").exists());
}

fn status(fake: &Fake) -> String {
    let store = rusqlite::Connection::open(fake.path("store/runs.db")).expect("store");
    store
        .query_row("SELECT status FROM job WHERE id = '1'", [], |row| {
            row.get(0)
        })
        .expect("job status")
}

#[test]
fn a_new_project_stays_on_unborn_main_until_the_first_local_merge() {
    let fake = Fake::without_vendor();
    fake.install("claude");
    fake.write_config(
        "default",
        &format!("{CONFIG}code-lead: {{ vendor: claude, model: sonnet, effort: medium }}\n"),
    );
    fake.set(
        "stdout",
        &claude_stream(r#"{"improve":false,"reasons":[]}"#),
    );
    fake.stdout_of(&["start", "--vendor", "claude", "Build a greeting CLI."]);
    assert_eq!(git(&fake, &["symbolic-ref", "HEAD"]), "refs/heads/main\n");
    assert_eq!(git(&fake, &["branch", "--list"]), "");

    // The same initialization works for packets already authored by a lead.
    let validation = VALIDATION.replace(
        "grep -q hello out.txt",
        "test \"$(sh greet.sh Sam)\" = 'hello Sam'",
    );
    let fake = ready(&validation);
    fs::write(fake.project_file("private"), "draft").expect("private");
    let packets = packets_of(&fake.stdout_of(&["packets", "start", "1"]));
    fake.wait_for_runs_to_end();
    for (id, packet) in ["o1", "o2"].iter().zip(&packets) {
        finish_in(
            &fake,
            id,
            packet,
            "greet.sh",
            "# Greet one person.\necho \"hello $1\"\n",
        );
    }
    fake.stdout_of(&["packets", "merge", "1"]);
    // A change made for the next job must not auto-apply this job.
    edit_table(&fake, &[("apply: ask", "apply: commit")]);
    let report = verify(&fake);
    assert!(
        report.contains("How would you like to finish job 1?"),
        "{report}"
    );
    for choice in ["pr ", "pr-merge ", "merge ", "keep "] {
        assert!(report.contains(choice), "{report}");
    }
    fake.stdout_of(&["packets", "wait", "1"]);
    assert_eq!(status(&fake), "awaiting_delivery");
    let refused = as_orchestrator(
        &fake,
        "o1",
        packets[0].0,
        &["packets", "finish", "1", "merge"],
    )
    .output()
    .expect("subordinate delivery");
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("only the lead"));
    let folder = fs::File::open(fake.project_file(".super-code/jobs/1")).unwrap();
    folder.try_lock().unwrap();
    assert!(
        fake.refused(&["packets", "finish", "1", "merge"], 1)
            .contains("cannot lock the job folder")
    );
    drop(folder);
    assert!(!fake.project_file("greet.sh").exists());
    assert_eq!(
        git(
            &fake,
            &["for-each-ref", "--format=%(refname)", "refs/heads"]
        ),
        "refs/heads/super-code/1/result\n"
    );
    assert_eq!(
        git(&fake, &["ls-tree", "-r", "--name-only", RESULT]),
        "greet.sh\n"
    );
    assert_eq!(git(&fake, &["log", RESULT, "--", "private"]), "");
    no_trees(&fake);
    assert!(
        fake.refused(&["packets", "remove", "1"], 1)
            .contains("discard")
    );
    assert!(deliver(&fake, "keep").contains(RESULT));
    assert_eq!(status(&fake), "finished");
    let repeated = fake.stdout_of(&["clean", "1"]);
    assert!(repeated.contains("Kept super-code/1/result") && !repeated.contains("How would you"));
    assert!(
        fake.refused(&["packets", "finish", "1", "pr"], 1)
            .contains("set up origin")
    );
    // Even ignored files should be preserved when git merges into unborn main.
    fs::write(fake.project_file(".gitignore"), "greet.sh\n").expect("ignore");
    fs::write(fake.project_file("greet.sh"), "local").expect("collision");
    assert!(
        fake.refused(&["packets", "finish", "1", "merge"], 1)
            .contains("already exists")
    );
    assert_eq!(
        fs::read_to_string(fake.project_file("greet.sh")).unwrap(),
        "local"
    );
    fs::remove_file(fake.project_file("greet.sh")).expect("resolve");
    git(&fake, &["add", "private"]);
    fs::write(fake.project_file("private"), "unstaged").expect("second edit");
    let merged = deliver(&fake, "merge");
    assert_eq!(deliver(&fake, "merge"), merged, "idempotent merge");
    assert_eq!(git(&fake, &["show", ":private"]), "draft", "the index");
    assert_eq!(
        fs::read_to_string(fake.project_file("private")).unwrap(),
        "unstaged"
    );
    assert_eq!(git(&fake, &["log", "main", "--", "private"]), "");
    assert_eq!(git(&fake, &["branch", "--list"]), "* main\n");
    // Once delivery finished, the person owns even a recreated branch
    // with the same name and commit.
    git(&fake, &["branch", RESULT, "main"]);
    assert_eq!(deliver(&fake, "merge"), merged);
    fake.stdout_of(&["packets", "remove", "1", "--force"]);
    assert_eq!(
        git(&fake, &["rev-parse", RESULT]),
        git(&fake, &["rev-parse", "main"])
    );
    let greet = std::process::Command::new("sh")
        .arg(fake.project_file("greet.sh"))
        .arg("Ada")
        .output()
        .unwrap();
    assert_eq!(greet.stdout, b"hello Ada\n");
    no_trees(&fake);
}

#[test]
fn writers_are_cleaned_up_and_unrelated_branches_and_worktrees_survive() {
    let (fake, packets) = started(VALIDATION, &[]);
    let run = packets[0].0;
    let writer = as_orchestrator(&fake, "o1", run, &["tree", "new"])
        .output()
        .expect("writer");
    let path = String::from_utf8(writer.stdout).expect("path");
    let path = path.trim();
    fs::write(std::path::Path::new(path).join("writer"), "ok").expect("write");
    let refused = as_orchestrator(&fake, "o1", run, &["check", "done"])
        .output()
        .expect("unfinished writer");
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("super-code tree merge"));
    fs::write(std::path::Path::new(path).join("temporary.pyc"), "cache").expect("build output");
    git(&fake, &["-C", path, "add", "-A"]);
    as_orchestrator(&fake, "o1", run, &["tree", "merge", path])
        .assert()
        .success();
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    let other = fake.path("work-super-code/1/other");
    git(
        &fake,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "super-code/1/other",
            other.to_str().unwrap(),
            "HEAD",
        ],
    );
    fs::write(other.join("draft"), "mine").expect("unrelated draft");
    fake.stdout_of(&["packets", "merge", "1"]);
    let late = packets[0].1.join("late.md");
    fs::write(&late, "late edit").expect("late");
    let blocked = fake.refused(&["packets", "verify", "1"], 1);
    assert!(
        blocked.contains("new work on refs/heads/super-code/1/o1"),
        "{blocked}"
    );
    assert!(late.exists());
    assert_eq!(git(&fake, &["show", "super-code/1/result:writer"]), "ok");
    assert_eq!(
        git(
            &fake,
            &[
                "ls-tree",
                "-r",
                "--name-only",
                RESULT,
                "--",
                "temporary.pyc"
            ]
        ),
        ""
    );
    fs::remove_file(&late).expect("saved elsewhere");
    let calls = fake.calls();
    let report = fake.stdout_of(&["clean", "1"]);
    assert_eq!(calls, fake.calls(), "resume without additional agents");
    assert!(
        report.contains("Removed 4 temporary worktree(s)"),
        "{report}"
    );
    assert_eq!(git(&fake, &["worktree", "list"]).lines().count(), 2);
    assert!(!std::path::Path::new(path).exists());
    assert_eq!(fs::read_to_string(other.join("draft")).unwrap(), "mine");
    assert_eq!(
        git(
            &fake,
            &[
                "for-each-ref",
                "--format=%(refname:short)",
                "refs/heads/super-code"
            ]
        ),
        "super-code/1/other\nsuper-code/1/result\n"
    );
    let attempts = fake.calls();
    assert!(
        fake.stdout_of(&["clean", "1"])
            .contains("Ready on super-code/1/result")
    );
    assert_eq!(attempts, fake.calls());
}

#[test]
fn the_result_is_checked_in_isolation_and_again_if_main_moves() {
    let validation = VALIDATION.replace(
        "grep -q hello out.txt",
        "grep -q hello out.txt && test -f draft.txt",
    );
    let fake = merged(&validation, &[]);
    let blocked = fake.refused(&["packets", "verify", "1"], 1);
    assert!(
        blocked.contains("failed checks without private working files"),
        "{blocked}"
    );
    assert_eq!(
        git(&fake, &["show", "super-code/1/merged:out.txt"]),
        "hello\n"
    );
    assert_eq!(git(&fake, &["branch", "--list", RESULT]), "");
    assert_eq!(git(&fake, &["worktree", "list"]).lines().count(), 4);

    let fake = merged(VALIDATION, &[]);
    git(&fake, &["branch", "-M", "main"]);
    verify(&fake);
    let checked = git(&fake, &["rev-parse", RESULT]);
    git(
        &fake,
        &["update-ref", "refs/heads/super-code/1/result", "main"],
    );
    assert!(
        fake.refused(&["packets", "finish", "1", "merge"], 1)
            .contains("moved or is missing")
    );
    assert!(!fake.project_file("out.txt").exists());
    git(
        &fake,
        &[
            "update-ref",
            "refs/heads/super-code/1/result",
            checked.trim(),
        ],
    );
    fs::write(fake.project_file("new"), "user change").expect("new");
    git(&fake, &["add", "new"]);
    git(&fake, &["commit", "-qm", "New change"]);
    git(&fake, &["switch", "-qc", "topic"]);
    deliver(&fake, "merge");
    assert_eq!(git(&fake, &["branch", "--show-current"]), "topic\n");
    assert_eq!(git(&fake, &["show", "main:out.txt"]), "hello\n");
    assert_eq!(git(&fake, &["show", "main:new"]), "user change");
    assert_eq!(git(&fake, &["branch", "--list", RESULT]), "");
    assert!(!fake.project_file("out.txt").exists());
    no_trees(&fake);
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

fn fake_github(fake: &Fake) {
    with_remote(fake);
    git(fake, &["push", "-q", "origin", "main"]);
    // Give the test remote a GitHub identity for URL discovery only. All
    // fetches and pushes still address a real, local-only bare repository.
    fake.install("git");
    fs::write(
        fake.path("bin/git"),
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
    )
    .unwrap();
    fake.install("gh");
    fs::write(fake.path("bin/gh"), GH).expect("fake GitHub CLI");
}

#[test]
fn pr_creation_and_merge_are_retryable_and_publish_no_private_snapshot() {
    let fake = merged(VALIDATION, &[]);
    fake_github(&fake);
    let before = git(&fake, &["ls-remote", "--heads", "origin"]);
    verify(&fake);
    assert_eq!(git(&fake, &["ls-remote", "--heads", "origin"]), before);
    assert!(!fake.path("state/gh-log").exists());
    let checked = git(&fake, &["rev-parse", RESULT]);
    let checked = checked.trim();
    fake.set("local", "no GitHub identity");
    let refused = fake.refused(&["packets", "finish", "1", "pr"], 1);
    assert!(refused.contains("GitHub HTTPS or SSH remote"), "{refused}");
    assert!(!fake.path("state/gh-log").exists());
    fs::remove_file(fake.path("state/local")).unwrap();
    fake.set("lost", "simulate a lost response");
    let refused = fake.refused(&["packets", "finish", "1", "pr"], 1);
    assert!(refused.contains("gh pr create failed"), "{refused}");
    assert_eq!(status(&fake), "awaiting_delivery");
    let report = fake.stdout_of(&["clean", "1"]);
    assert!(
        report.contains(&format!("Pushed {}", &checked[..10])),
        "{report}"
    );
    let open = deliver(&fake, "pr");
    assert!(open.contains("https://github.com/example/test/pull/1"));
    assert_eq!(deliver(&fake, "pr"), open);
    assert_eq!(status(&fake), "finished");
    let remote = fake.path("remote.git");
    let bare = remote.to_str().unwrap();
    assert_eq!(
        git(
            &fake,
            &["-C", bare, "log", "--all", "--", "draft.txt", ".super-code"]
        ),
        "",
        "the private snapshot is absent from all published history"
    );
    assert_eq!(
        git(&fake, &["ls-remote", "--heads", "origin"])
            .lines()
            .count(),
        2
    );
    fake.set("elsewhere", "mismatched pull request");
    let wrong = fake.refused(&["packets", "finish", "1", "pr-merge"], 1);
    assert!(wrong.contains("no longer matches"), "{wrong}");
    fs::remove_file(fake.path("state/elsewhere")).unwrap();
    fake.set("queued", "checks pending");
    let queued = fake.refused(&["packets", "finish", "1", "pr-merge"], 1);
    assert!(queued.contains("still open or queued"), "{queued}");
    assert_eq!(git(&fake, &["rev-parse", RESULT]).trim(), checked);
    fs::remove_file(fake.path("state/queued")).expect("checks passed");
    let report = deliver(&fake, "pr-merge");
    assert!(report.contains("Merged into main on GitHub"), "{report}");
    assert_eq!(deliver(&fake, "pr-merge"), report);
    let calls = fs::read_to_string(fake.path("state/gh-log")).expect("calls");
    assert_eq!(calls.matches("pr create ").count(), 1, "{calls}");
    assert_eq!(calls.matches("pr merge ").count(), 2, "{calls}");
    assert_eq!(
        git(&fake, &["ls-remote", "--heads", "origin"]),
        format!("{checked}\trefs/heads/main\n")
    );
    assert_eq!(git(&fake, &["branch", "--list", RESULT]), "");
    no_trees(&fake);
}

#[test]
fn unpushed_user_history_and_a_different_remote_head_block_publication() {
    let fake = merged(VALIDATION, &[]);
    fake_github(&fake);
    fs::write(fake.project_file("mine"), "private").expect("mine");
    git(&fake, &["add", "mine"]);
    git(&fake, &["commit", "-qm", "Local commit"]);
    verify(&fake);
    let before = git(&fake, &["ls-remote", "--heads", "origin"]);
    let blocked = fake.refused(&["packets", "finish", "1", "pr-merge"], 1);
    assert!(blocked.contains("unrelated local history"), "{blocked}");
    assert_eq!(git(&fake, &["ls-remote", "--heads", "origin"]), before);
    let result = git(&fake, &["rev-parse", RESULT]);
    let head = format!("HEAD^:refs/heads/super-code/1-{}", &result[..12]);
    git(&fake, &["push", "-q", "origin", &head]);
    let before = git(&fake, &["ls-remote", "--heads", "origin"]);
    let blocked = fake.refused(&["packets", "finish", "1", "pr-merge"], 1);
    assert!(blocked.contains("remote job branch has moved"), "{blocked}");
    assert_eq!(git(&fake, &["ls-remote", "--heads", "origin"]), before);
    assert_eq!(git(&fake, &["rev-parse", RESULT]), result);
    no_trees(&fake);
}
