//! Tests the end of a job: the audit's findings go to an agent that fixes or leaves
//! each with a reason, the result is committed onto the person's branch whatever they
//! did since the job started, and the final message names first everything not done.

use std::fs;

use crate::support::{Fake, stderr_of};
use crate::trees::{finish, git, set_apply, started};

/// A merged job whose agents do `act`, with `$prompt` their prompt and
/// `$record` the record file it names.
fn merged(act: &str) -> Fake {
    let (fake, packets) = started();
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    fake.stdout_of(&["packets", "merge", "1"]);
    let record = r#"record=$(printf '%s\n' "$prompt" | sed -n 's/^When you end, write to \(.*\):$/\1/p' | head -1)"#;
    fake.set("act", &format!("prompt=$(cat)\n{record}\n{act}"));
    fake
}

fn verify(fake: &Fake) -> String {
    fake.stdout_of(&["packets", "verify", "1"])
}

fn tracked(fake: &Fake, file: &str) -> String {
    git(fake, &["show", &format!("HEAD:{file}")])
}

#[test]
fn the_fixer_decides_each_finding_and_the_one_it_leaves_is_named_first() {
    let act = r#"
case "$prompt" in
  *"Your task: the audit"*)
    path=$(printf '%s\n' "$prompt" | sed -n 's/^Write your findings as JSON to \(.*\):$/\1/p')
    echo '{"findings":[{"severity":"blocking","file":"out.txt","line":1,"claim":"says hello without a name.","evidence":"line 1"},{"severity":"note","file":"out.txt","line":1,"claim":"could shout.","evidence":"line 1"}]}' > "$path" ;;
  *"Decide for each one"*)
    echo 'hello, you' > out.txt
    echo '{"resolved":["F1 out.txt:1 named the person"],"left":[{"finding":"F2","reason":"shouting is not a defect."}]}' > "$record" ;;
esac
"#;
    let fake = merged(act);
    let table = fake.config_path("orchestration");
    let text = fs::read_to_string(&table).expect("table");
    fs::write(&table, text.replace("small_below: 50", "small_below: 1")).expect("table");

    let report = verify(&fake);

    assert!(report.starts_with("NOT DONE: "), "{report}");
    assert!(
        report.contains("  - Flaw not fixed: F2 note out.txt:1 could shout. Reason: left by the fixer: shouting is not a defect.\n"),
        "{report}"
    );
    assert!(!report.contains("Flaw not fixed: F1"), "{report}");
    assert!(report.contains("audit-fix (freehand, run "), "{report}");
    assert!(
        report.contains("Flaw not fixed: F2"),
        "only the finding left is named"
    );
    assert_eq!(
        tracked(&fake, "out.txt"),
        "hello, you\n",
        "the fix is committed on the person's branch"
    );
}

#[test]
fn a_job_with_nothing_left_says_so_in_one_line_and_lands_on_the_unmoved_branch() {
    let fake = merged("");
    let notes = fake.project_file(".super-code/jobs/1/o1/validation.yaml");
    assert!(notes.is_file());

    let report = verify(&fake);

    assert!(
        report.contains("Applied: 1 commit(s) on your branch "),
        "{report}"
    );
    assert!(
        report.contains("Your uncommitted changes stay uncommitted."),
        "{report}"
    );
    assert_eq!(
        fs::read_to_string(fake.project_file("out.txt")).expect("out"),
        "hello\n"
    );
    assert_eq!(
        git(&fake, &["log", "--format=%s"]),
        "Write out.txt.\nbase\n"
    );
    assert!(
        git(&fake, &["status", "--porcelain"]).contains("?? draft.txt\n"),
        "the person's draft stays theirs, uncommitted"
    );
}

#[test]
fn commits_the_person_made_since_the_start_stay_under_the_result() {
    let fake = merged("");
    fs::write(fake.project_file("mine.txt"), "mine\n").expect("mine");
    git(&fake, &["add", "mine.txt"]);
    git(&fake, &["commit", "-q", "-m", "mine"]);

    let report = verify(&fake);

    assert!(report.contains("Applied: 1 commit(s)"), "{report}");
    assert_eq!(
        git(&fake, &["log", "--format=%s"]),
        "Write out.txt.\nmine\nbase\n"
    );
}

#[test]
fn a_branch_the_person_left_gets_the_result_and_their_tree_is_untouched() {
    let fake = merged("");
    let start = git(&fake, &["symbolic-ref", "--short", "HEAD"]);
    git(&fake, &["checkout", "-q", "-b", "elsewhere"]);

    let report = verify(&fake);

    assert!(
        report.contains("It was not checked out, so no file of yours changed."),
        "{report}"
    );
    assert!(!fake.project_file("out.txt").exists());
    assert_eq!(
        git(&fake, &["show", &format!("{}:out.txt", start.trim())]),
        "hello\n"
    );
    assert_eq!(git(&fake, &["log", "--format=%s", "elsewhere"]), "base\n");
}

#[test]
fn uncommitted_work_in_the_way_is_never_lost_and_the_message_says_how_to_apply() {
    let fake = merged("");
    fs::write(fake.project_file("out.txt"), "mine\n").expect("mine");

    let report = verify(&fake);

    assert!(report.starts_with("NOT DONE: "), "{report}");
    assert!(report.contains("  - Not applied: your uncommitted changes to out.txt conflict with the job's change, so nothing was applied: your branch and your changes are as they were. Commit or stash them first. The result is committed on the branch super-code/1/merged; to bring it onto your branch, run `super-code clean 1`, which runs only this step again (the clean-up itself is done).\n"), "{report}");
    assert_eq!(
        fs::read_to_string(fake.project_file("out.txt")).expect("out"),
        "mine\n"
    );
    assert_eq!(git(&fake, &["log", "--format=%s"]), "base\n");
    assert_eq!(git(&fake, &["stash", "list"]), "");

    fs::remove_file(fake.project_file("out.txt")).expect("move it away");
    let again = fake.stdout_of(&["clean", "1"]);
    assert!(again.contains("Applied: 1 commit(s)"), "{again}");
}

#[test]
fn uncommitted_edits_to_a_file_the_job_changed_are_put_back_on_top_when_they_fit() {
    let (fake, packets) = started();
    fs::write(packets[0].1.join("kept.txt"), "kept\nfrom the job\n").expect("the job's edit");
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    fake.stdout_of(&["packets", "merge", "1"]);
    fs::write(fake.project_file("kept.txt"), "mine\nkept\n").expect("the person's edit");

    let report = verify(&fake);

    assert!(
        report.contains("Your uncommitted changes, also to kept.txt, stay uncommitted on top."),
        "{report}"
    );
    assert_eq!(tracked(&fake, "kept.txt"), "kept\nfrom the job\n");
    assert_eq!(
        fs::read_to_string(fake.project_file("kept.txt")).expect("kept"),
        "mine\nkept\nfrom the job\n"
    );
    assert_eq!(git(&fake, &["stash", "list"]), "");
}

#[test]
fn a_conflict_with_the_persons_new_commit_goes_to_an_agent_and_is_gated() {
    let act = r#"
case "$prompt" in
  *"Resolve every conflict"*) printf 'hello\ntheirs\n' > out.txt ;;
esac
"#;
    let fake = merged(act);
    fs::write(fake.project_file("out.txt"), "theirs\n").expect("theirs");
    git(&fake, &["add", "out.txt"]);
    git(&fake, &["commit", "-q", "-m", "theirs"]);

    let report = verify(&fake);

    assert!(
        report.contains("(an agent resolved conflicts in out.txt)"),
        "{report}"
    );
    assert_eq!(tracked(&fake, "out.txt"), "hello\ntheirs\n");
    assert_eq!(
        fs::read_to_string(fake.project_file("out.txt")).expect("out"),
        "hello\ntheirs\n"
    );
}

#[test]
fn a_conflict_the_agent_cannot_resolve_leaves_the_branch_and_names_it() {
    let fake = merged("");
    fs::write(fake.project_file("out.txt"), "theirs\n").expect("theirs");
    git(&fake, &["add", "out.txt"]);
    git(&fake, &["commit", "-q", "-m", "theirs"]);

    let report = verify(&fake);

    assert!(
        report.contains("  - Not applied: bringing the job's commit "),
        "{report}"
    );
    assert!(
        report.contains("stopped on conflicts in out.txt, and the agent left conflict markers."),
        "{report}"
    );
    assert_eq!(git(&fake, &["log", "--format=%s"]), "theirs\nbase\n");
    assert_eq!(
        fs::read_to_string(fake.project_file("out.txt")).expect("out"),
        "theirs\n"
    );
}

#[test]
fn the_switch_keeps_the_result_on_the_jobs_branch() {
    let fake = merged("");
    set_apply(&fake, "none");

    let report = verify(&fake);

    assert!(
        report.contains("  - Not applied: config-orchestration.yaml says `apply: none`"),
        "{report}"
    );
    assert_eq!(git(&fake, &["log", "--format=%s"]), "base\n");
    let refused = fake
        .super_code(&["packets", "apply", "1"])
        .output()
        .expect("apply");
    assert!(refused.status.success(), "{}", stderr_of(&refused));
}

#[test]
fn a_fix_that_removes_a_test_after_the_tests_lens_is_discarded_and_named_first() {
    let (fake, packets) = started();
    fs::create_dir_all(packets[0].1.join("tests")).expect("tests");
    fs::write(
        packets[0].1.join("tests/out.bats"),
        "@test \"says_hello\" grep -q hello out.txt\n@test \"one_line\" wc -l out.txt\n",
    )
    .expect("the job's tests");
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    fake.stdout_of(&["packets", "merge", "1"]);
    let record = r#"record=$(printf '%s\n' "$prompt" | sed -n 's/^When you end, write to \(.*\):$/\1/p' | head -1)"#;
    let act = r#"
case "$prompt" in
  *"Your task: the audit"*)
    path=$(printf '%s\n' "$prompt" | sed -n 's/^Write your findings as JSON to \(.*\):$/\1/p')
    echo '{"findings":[{"severity":"note","file":"tests/out.bats","line":2,"claim":"one_line checks nothing.","evidence":"line 2"}]}' > "$path" ;;
  *"Decide for each one"*|*"super-code checked your work"*)
    printf '@test "says_hello" grep -q hello out.txt\n' > tests/out.bats
    echo '{"resolved":["F1 tests/out.bats:2 removed the empty test"],"left":[]}' > "$record" ;;
esac
"#;
    fake.set("act", &format!("prompt=$(cat)\n{record}\n{act}"));
    let table = fake.config_path("orchestration");
    let text = fs::read_to_string(&table).expect("table");
    fs::write(&table, text.replace("small_below: 50", "small_below: 1")).expect("table");

    let report = verify(&fake);

    assert!(report.starts_with("NOT DONE: "), "{report}");
    assert!(
        report.contains("  - Flaw not fixed: F1 note tests/out.bats:2 one_line checks nothing. Reason: the fix was not kept: discarded: after one retry, still: removes the test tests/out.bats::one_line; this step may change a test that is wrong, never remove one"),
        "{report}"
    );
    assert_eq!(
        tracked(&fake, "tests/out.bats"),
        "@test \"says_hello\" grep -q hello out.txt\n@test \"one_line\" wc -l out.txt\n",
        "both tests reach the person's branch"
    );
}
