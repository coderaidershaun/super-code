//! Provides the tests of the end of a job — the result committed onto the person's
//! branch whatever they did since the job started, a conflict resolved by one gated
//! agent, and the final message that names first what is not done — to
//! support a result that lands by itself so that it never costs the person a change
//! of their own.

use std::fs;

use crate::support::Fake;
use crate::support::job::{
    VALIDATION, act, edit_table, finish, git, merged, packets_of, ready, started,
};

fn verify(fake: &Fake) -> String {
    fake.stdout_of(&["packets", "verify", "1"])
}

/// A merged job whose agents, but the clean-up orchestrator, do `script`.
fn acting(script: &str) -> Fake {
    let fake = merged(VALIDATION, &[]);
    edit_table(&fake, &[("apply: ask", "apply: commit")]);
    act(&fake, "", script);
    fake
}

#[test]
fn the_result_lands_on_the_persons_branch_and_the_message_names_first_what_is_not_done() {
    // Nothing left: one line, on the unmoved branch, the person's draft left as it was.
    let fake = acting("");
    let report = verify(&fake);
    assert!(
        report.contains("Applied: 1 commit(s) on your branch ")
            && report.contains("Your uncommitted changes stay uncommitted."),
        "a job with nothing left:\n{report}"
    );
    assert_eq!(
        fs::read_to_string(fake.project_file("out.txt")).expect("out"),
        "hello\n",
        "the applied file"
    );
    assert_eq!(
        git(&fake, &["log", "--format=%s"]),
        "Write out.txt.\nbase\n",
        "one commit on the branch"
    );
    assert!(
        git(&fake, &["status", "--porcelain"]).contains("?? draft.txt\n"),
        "the person's draft stays theirs, uncommitted"
    );
    // The result is on the person's branch, so the job's own worktrees and branches go.
    assert!(
        report.contains(
            "Removed: 3 worktree(s) and 3 local branch(es) of job 1, now that its result is on \
             your branch.\n"
        ),
        "what was removed:\n{report}"
    );
    assert_eq!(
        (
            git(&fake, &["worktree", "list"]).lines().count(),
            git(
                &fake,
                &["for-each-ref", "refs/heads/super-code", "refs/super-code"]
            ),
        ),
        (1, String::new()),
        "nothing of the job is left in git"
    );
    assert!(
        !fake.path("work-super-code").exists(),
        "the folder of the job's worktrees is gone with them"
    );
    let again = fake.stdout_of(&["clean", "1"]);
    assert!(
        !again.contains("Not pushed")
            && report.ends_with(&again[again.find("\nClean-up of job 1").expect("the report")..])
            && report.starts_with(&again[..again.find("\nClean-up of job 1").expect("the report")]),
        "the report is shown again as it was:\n{again}"
    );

    // `apply: none` keeps the result on the job's branch, and so its worktrees.
    let fake = acting("");
    edit_table(&fake, &[("apply: commit", "apply: none")]);
    let report = verify(&fake);
    assert!(
        report.contains("  - Not applied: config-orchestration.yaml says `apply: none`")
            && report.contains("\nKept: the result is not on your branch, so the job's worktrees stay in ")
            && report.contains("/1 and its branches under super-code/1/; `super-code packets remove 1` removes them.\n"),
        "apply: none:\n{report}"
    );
    assert_eq!(
        git(&fake, &["log", "--format=%s"]),
        "base\n",
        "the branch is untouched"
    );

    // A repository with no commit yet: the branch starts with the files the
    // person had, and the result goes on top.
    let fake = ready(VALIDATION);
    edit_table(&fake, &[("apply: ask", "apply: commit")]);
    git(&fake, &["init", "-q"]);
    fs::write(fake.project_file("draft.txt"), "draft\n").expect("draft");
    let packets = packets_of(&fake.stdout_of(&["packets", "start", "1"]));
    fake.wait_for_runs_to_end();
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    fake.stdout_of(&["packets", "merge", "1"]);
    act(&fake, "", "");
    let report = verify(&fake);
    assert!(
        report.contains("It had no commit when the job started, so its first commit now holds")
            && !report.contains("Not applied"),
        "a branch with no commit:\n{report}"
    );
    assert_eq!(
        git(&fake, &["log", "--format=%s"]),
        "Write out.txt.\nsuper-code: the base of job 1\n",
        "the base, then the result"
    );
    assert_eq!(
        git(&fake, &["status", "--porcelain"]),
        "",
        "the person's files are as they were, and committed"
    );
}

#[test]
fn what_the_person_did_since_the_start_stays_theirs_and_the_result_goes_on_top() {
    // Commits the person made since the start stay under the result.
    let fake = acting("");
    fs::write(fake.project_file("mine.txt"), "mine\n").expect("mine");
    git(&fake, &["add", "mine.txt"]);
    git(&fake, &["commit", "-q", "-m", "mine"]);
    assert!(
        verify(&fake).contains("Applied: 1 commit(s)"),
        "after the person's commit"
    );
    assert_eq!(
        git(&fake, &["log", "--format=%s"]),
        "Write out.txt.\nmine\nbase\n",
        "the result on top"
    );

    // A branch the person left gets the result; their checkout is untouched.
    let fake = acting("");
    let start = git(&fake, &["symbolic-ref", "--short", "HEAD"]);
    git(&fake, &["checkout", "-q", "-b", "elsewhere"]);
    assert!(
        verify(&fake).contains("It was not checked out, so no file of yours changed."),
        "a branch the person left"
    );
    assert!(
        !fake.project_file("out.txt").exists(),
        "the checkout is untouched"
    );
    assert_eq!(
        git(&fake, &["show", &format!("{}:out.txt", start.trim())]),
        "hello\n",
        "the left branch"
    );
    assert_eq!(
        git(&fake, &["log", "--format=%s", "elsewhere"]),
        "base\n",
        "the checked-out branch"
    );

    // Uncommitted work in the way is never lost, and the message says how to apply.
    let fake = acting("");
    fs::write(fake.project_file("out.txt"), "mine\n").expect("mine");
    let report = verify(&fake);
    assert!(
        report.starts_with("NOT DONE: ") && report.contains(
            "  - Not applied: your uncommitted changes to out.txt conflict with the job's change, so \
             nothing was applied: your branch and your changes are as they were. Commit or stash them \
             first. The result is committed on the branch super-code/1/merged; to bring it onto your \
             branch, run `super-code clean 1`, which runs only this step again (the clean-up itself is done).\n"
        ),
        "uncommitted work in the way:\n{report}"
    );
    assert_eq!(
        fs::read_to_string(fake.project_file("out.txt")).expect("out"),
        "mine\n",
        "the person's file"
    );
    assert_eq!(
        (
            git(&fake, &["log", "--format=%s"]),
            git(&fake, &["stash", "list"])
        ),
        ("base\n".to_owned(), String::new()),
        "nothing was applied and nothing stashed"
    );
    fs::remove_file(fake.project_file("out.txt")).expect("move it away");
    assert!(
        fake.stdout_of(&["clean", "1"])
            .contains("Applied: 1 commit(s)"),
        "clean 1 applies it"
    );

    // Uncommitted edits to a file the job changed are put back on top when they fit.
    let (fake, packets) = started(VALIDATION, &[]);
    edit_table(&fake, &[("apply: ask", "apply: commit")]);
    fs::write(packets[0].1.join("kept.txt"), "kept\nfrom the job\n").expect("the job's edit");
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    fake.stdout_of(&["packets", "merge", "1"]);
    fs::write(fake.project_file("kept.txt"), "mine\nkept\n").expect("the person's edit");
    assert!(
        verify(&fake)
            .contains("Your uncommitted changes, also to kept.txt, stay uncommitted on top."),
        "the person's edits on top"
    );
    assert_eq!(
        git(&fake, &["show", "HEAD:kept.txt"]),
        "kept\nfrom the job\n",
        "the job's edit is committed"
    );
    assert_eq!(
        fs::read_to_string(fake.project_file("kept.txt")).expect("kept"),
        "mine\nkept\nfrom the job\n",
        "the person's edit is on top"
    );
    assert_eq!(
        git(&fake, &["stash", "list"]),
        "",
        "nothing is left stashed"
    );
}

#[test]
fn a_conflict_with_the_persons_new_commit_goes_to_an_agent_and_is_gated() {
    // An agent resolves it, and the result is committed.
    let fake = acting(
        r#"
case "$prompt" in
  *"Resolve every conflict"*) printf 'hello\ntheirs\n' > out.txt ;;
esac
"#,
    );
    fs::write(fake.project_file("out.txt"), "theirs\n").expect("theirs");
    git(&fake, &["add", "out.txt"]);
    git(&fake, &["commit", "-q", "-m", "theirs"]);
    let report = verify(&fake);
    assert!(
        report.contains("(an agent resolved conflicts in out.txt)"),
        "a resolved conflict:\n{report}"
    );
    assert_eq!(
        git(&fake, &["show", "HEAD:out.txt"]),
        "hello\ntheirs\n",
        "the resolution is committed"
    );
    assert_eq!(
        fs::read_to_string(fake.project_file("out.txt")).expect("out"),
        "hello\ntheirs\n",
        "the person's tree has it"
    );

    // An agent that leaves markers leaves the branch as it was, and the message names it.
    let fake = acting("");
    fs::write(fake.project_file("out.txt"), "theirs\n").expect("theirs");
    git(&fake, &["add", "out.txt"]);
    git(&fake, &["commit", "-q", "-m", "theirs"]);
    let report = verify(&fake);
    assert!(
        report.contains("  - Not applied: bringing the job's commit ")
            && report
                .contains("stopped on conflicts in out.txt, and the agent left conflict markers."),
        "an unresolved conflict:\n{report}"
    );
    assert_eq!(
        git(&fake, &["log", "--format=%s"]),
        "theirs\nbase\n",
        "the branch is as it was"
    );
    assert_eq!(
        fs::read_to_string(fake.project_file("out.txt")).expect("out"),
        "theirs\n",
        "the person's file"
    );
}
