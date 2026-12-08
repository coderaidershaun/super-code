//! Provides the tests of the end of a job — the audit's findings fixed or left with
//! a reason, the result committed onto the person's branch whatever they did since
//! the job started, and the final message that names first what is not done — to
//! support a result that lands by itself so that it never costs the person a change
//! of their own.

use std::fs;

use crate::support::Fake;
use crate::support::job::{VALIDATION, act, edit_table, finish, git, merged, started};

fn verify(fake: &Fake) -> String {
    fake.stdout_of(&["packets", "verify", "1"])
}

/// A merged job whose agents do `script`.
fn acting(script: &str) -> Fake {
    let fake = merged(VALIDATION, &[]);
    act(&fake, script);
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
    let applied = fake.refused(&["packets", "apply", "1"], 1);
    assert!(
        applied.contains("its result is committed on your branch already"),
        "apply after the result landed: {applied}"
    );

    // The fixer decides each finding; the one it leaves is named first.
    let fake = acting(
        r#"
case "$prompt" in
  *"Your task: the audit"*)
    path=$(printf '%s\n' "$prompt" | sed -n 's/^Write your findings as JSON to \(.*\):$/\1/p')
    echo '{"findings":[{"severity":"blocking","file":"out.txt","line":1,"claim":"says hello without a name.","evidence":"line 1"},{"severity":"note","file":"out.txt","line":1,"claim":"could shout.","evidence":"line 1"}]}' > "$path" ;;
  *"Decide for each one"*)
    echo 'hello, you' > out.txt
    echo '{"resolved":["F1 out.txt:1 named the person"],"left":[{"finding":"F2","reason":"shouting is not a defect."}]}' > "$record" ;;
esac
"#,
    );
    edit_table(&fake, &[("small_below: 50", "small_below: 1")]);
    let report = verify(&fake);
    assert!(
        report.starts_with("NOT DONE: ")
            && report.contains(
                "  - Flaw not fixed: F2 note out.txt:1 could shout. Reason: left by the fixer: shouting is not a defect.\n"
            )
            && !report.contains("Flaw not fixed: F1")
            && report.contains("audit-fix (freehand, run "),
        "only the finding left is named:\n{report}"
    );
    assert_eq!(
        git(&fake, &["show", "HEAD:out.txt"]),
        "hello, you\n",
        "the fix is committed on the person's branch"
    );

    // A fix that removes a test after the tests lens is discarded and named first.
    let (fake, packets) = started(VALIDATION, &[]);
    fs::create_dir_all(packets[0].1.join("tests")).expect("tests");
    let tests = "@test \"says_hello\" grep -q hello out.txt\n@test \"one_line\" wc -l out.txt\n";
    fs::write(packets[0].1.join("tests/out.bats"), tests).expect("the job's tests");
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    fake.stdout_of(&["packets", "merge", "1"]);
    act(
        &fake,
        r#"
case "$prompt" in
  *"Your task: the audit"*)
    path=$(printf '%s\n' "$prompt" | sed -n 's/^Write your findings as JSON to \(.*\):$/\1/p')
    echo '{"findings":[{"severity":"note","file":"tests/out.bats","line":2,"claim":"one_line checks nothing.","evidence":"line 2"}]}' > "$path" ;;
  *"Decide for each one"*|*"super-code checked your work"*)
    printf '@test "says_hello" grep -q hello out.txt\n' > tests/out.bats
    echo '{"resolved":["F1 tests/out.bats:2 removed the empty test"],"left":[]}' > "$record" ;;
esac
"#,
    );
    edit_table(&fake, &[("small_below: 50", "small_below: 1")]);
    let report = verify(&fake);
    assert!(
        report.starts_with("NOT DONE: ")
            && report.contains(
                "  - Flaw not fixed: F1 note tests/out.bats:2 one_line checks nothing. Reason: the \
                 fix was not kept: discarded: after one retry, still: removes the test \
                 tests/out.bats::one_line; this step may change a test that is wrong, never remove one"
            ),
        "a fix that removes a test:\n{report}"
    );
    assert_eq!(
        git(&fake, &["show", "HEAD:tests/out.bats"]),
        tests,
        "both tests reach the person's branch"
    );

    // `apply: none` keeps the result on the job's branch.
    let fake = acting("");
    edit_table(&fake, &[("apply: commit", "apply: none")]);
    let report = verify(&fake);
    assert!(
        report.contains("  - Not applied: config-orchestration.yaml says `apply: none`"),
        "apply: none:\n{report}"
    );
    assert_eq!(
        git(&fake, &["log", "--format=%s"]),
        "base\n",
        "the branch is untouched"
    );
    fake.stdout_of(&["packets", "apply", "1"]);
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
