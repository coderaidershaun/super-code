//! Provides the tests of the clean-up after the validated commit — each lens resolves
//! or labels inside its scope and flags, architecture may move code and its callers, a
//! small change gets one run, the tests lens keeps the fewest tests that still catch,
//! and the branch is pushed — to support a result that is cleaner than the work that
//! made it so that no clean-up is kept that breaks a must or strays from the job.

use std::fs;

use crate::support::job::{VALIDATION, act, edit_table, finish, git, started, with_remote};
use crate::support::{Fake, stderr_of, test_git};

/// The work of each fake agent, chosen by its prompt.
const ACT: &str = r#"
case "$prompt" in
  *"Now only label"*) printf '# SMELL: left as it is; the fix broke a check.\n' >> lib.sh ;;
  *"super-code checked your work"*) echo "still broken" > out.txt ;;
  *"Your lens is pruning"*)
    grep -v unused lib.sh > lib.tmp; mv lib.tmp lib.sh
    echo '{"resolved":["lib.sh:7 removed the unused function"]}' > "$record" ;;
  *"Your lens is ergonomics"*) echo changed > kept.txt ;;
  *"Answer one question"*)
    echo '{"answer":"no","reasons":["The change adds one function to one file."]}' > "$record" ;;
  *"Your lens is commenting"*) grep -v SMELL lib.sh > lib.tmp; mv lib.tmp lib.sh ;;
  *"Your task: the audit"*)
    path=$(printf '%s\n' "$prompt" | sed -n 's/^Write your findings as JSON to \(.*\):$/\1/p')
    echo '{"findings":[{"severity":"blocking","file":"lib.sh","line":2,"claim":"greet says hello.","evidence":"line 2"},{"severity":"note","file":"nowhere.sh","line":3,"claim":"no such file."}]}' > "$path" ;;
  *"An audit of the cleaned-up result reported"*) echo broken > out.txt ;;
  *"This change is small"*) echo new > new.txt ;;
esac
"#;

const LIB: &str = "\
# Greets the person.
greet() { echo hello; }

# SMELL: reads a global that the caller sets.
shout() { echo \"$LOUD\"; }

unused() { echo never; }
";

/// A job merged and ready for `verify`, with lib.sh added by o1, and `act`
/// as the agents' work.
fn merged_with(base: &[(&str, &str)], script: &str) -> Fake {
    let (fake, packets) = started(VALIDATION, base);
    fs::write(packets[0].1.join("lib.sh"), LIB).expect("lib");
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    fake.stdout_of(&["packets", "merge", "1"]);
    act(&fake, script);
    fake
}

fn merged() -> Fake {
    merged_with(&[], ACT)
}

/// The table with only the architecture lens and no audit, for every change.
pub const ONLY_ARCHITECTURE: [(&str, &str); 5] = [
    ("small_below: 50", "small_below: 1"),
    ("    - { lens: prune, purpose: code-clean-prune }\n", ""),
    (
        "    - { lens: ergonomics, purpose: code-clean-ergonomics }\n",
        "",
    ),
    (
        "    - { lens: commenting, purpose: code-clean-commenting }\n",
        "",
    ),
    (
        "  audit: { purpose: code-clean-audit, fix: freehand }\n",
        "",
    ),
];

#[test]
fn each_lens_resolves_or_labels_inside_its_limits_and_the_branch_is_pushed() {
    let fake = merged();
    let remote = with_remote(&fake);
    edit_table(&fake, &[("small_below: 50", "small_below: 1")]);

    let report = fake.stdout_of(&["packets", "verify", "1"]);

    let has = |text: &str| {
        assert!(
            report.contains(text),
            "each lens: no `{text}` in:\n{report}"
        )
    };
    has("the change has 8 changed lines, so each lens ran.\n");
    has(
        "after all 2 gating checks passed: lib.sh; +0 -1\n  resolved 1 (its word); labelled 0 (from the diff)\n",
    );
    has(
        "discarded: after one retry, still: changes kept.txt, which the job did not change, and no recorded move or rename of the job's code explains it; then labelled in ",
    );
    has(
        "labelled 1 (from the diff)\n    lib.sh:7 # SMELL: left as it is; the fix broke a check.\n",
    );
    has("no. The change adds one function to one file.\n  changed nothing");
    has(
        "discarded: after one retry, still: removes the flag `# SMELL: reads a global that the caller sets.` at lib.sh:4 while the code it flags stays; then labelled in ",
    );
    has(
        "1 finding(s), 1 blocking; 1 dropped for want of a file and line that exist\n  blocking lib.sh:2 greet says hello.\n",
    );
    has(
        "discarded: after one retry, still: o1 M1 (`grep -q hello out.txt`): exit 1 (expected 0); then labelled in ",
    );
    let base = git(&fake, &["rev-parse", "refs/super-code/1/base"])[..7].to_owned();
    has(&format!(
        "Pushed: super-code/1/merged to origin as super-code/1-{}, at ",
        base.trim()
    ));

    let log = git(&fake, &["log", "--format=%s", "super-code/1/merged"]);
    assert!(log.starts_with("super-code clean-up of job 1: audit-fix\nsuper-code clean-up of job 1: commenting\nsuper-code clean-up of job 1: ergonomics\nsuper-code clean-up of job 1: prune\nWrite out.txt.\n"), "a commit for each lens kept: {log}");
    let message = git(
        &fake,
        &["log", "-1", "--format=%B", "super-code/1/merged~3"],
    );
    assert!(
        message.contains("Files: lib.sh.\nLines: +0 -1.\nLabels: 0.\n"),
        "prune's commit message: {message}"
    );
    let lib = git(&fake, &["show", "super-code/1/merged:lib.sh"]);
    assert!(
        lib.contains("# SMELL: reads a global") && !lib.contains("unused"),
        "prune's work is kept, the flag too"
    );
    let out = git(&fake, &["show", "super-code/1/merged:out.txt"]);
    assert_eq!(out, "hello\n", "the broken fix is not kept");
    let kept = git(&fake, &["show", "super-code/1/merged:kept.txt"]);
    assert_eq!(kept, "kept\n", "a change outside the job is not kept");
    let pushed = test_git()
        .args(["rev-parse", &format!("super-code/1-{}", base.trim())])
        .current_dir(&remote)
        .output()
        .expect("git");
    assert_eq!(
        String::from_utf8_lossy(&pushed.stdout),
        git(&fake, &["rev-parse", "super-code/1/merged"]),
        "the branch is pushed"
    );
    // The person's branch gets the same commits, after its own.
    assert_eq!(
        git(&fake, &["log", "--format=%s", "HEAD~5..HEAD"]),
        git(
            &fake,
            &[
                "log",
                "--format=%s",
                "super-code/1/merged~5..super-code/1/merged"
            ]
        ),
        "the person's branch gets the same commits"
    );
    assert_eq!(
        git(&fake, &["log", "--format=%s", "HEAD~5"]),
        "base\n",
        "the person's branch under the commits"
    );
    assert!(
        report.starts_with("NOT DONE: "),
        "each lens: what is not done comes first:\n{report}"
    );
    has(
        "  - Flaw not fixed: F1 blocking lib.sh:2 greet says hello. Reason: the fix was not kept: discarded: after one retry",
    );
    has("  - The ergonomics clean-up's work was not kept: discarded: ");
    has("  - Label left in the code (`super-code smells` lists them all): lib.sh:");
    has("Applied: 5 commit(s) on your branch ");
}

#[test]
fn architecture_moves_code_and_updates_its_callers_or_labels_the_change_and_writes_its_brief() {
    let act = r#"
case "$prompt" in
  *"Answer one question"*)
    sed 's/lib.sh/greet.sh/' caller.txt > c.tmp; mv c.tmp caller.txt
    grep '^greet' lib.sh > greet.sh; grep -v '^greet' lib.sh > l.tmp; mv l.tmp lib.sh
    mkdir -p __pycache__; echo x > __pycache__/greet.pyc
    echo '{"answer":"yes","reasons":["greet is a concern of its own."],"resolved":["lib.sh:2 moved greet to greet.sh"],"moves":[{"from":"lib.sh","to":"greet.sh"}]}' > "$record" ;;
esac
"#;
    let fake = merged_with(&[("caller.txt", "source lib.sh\n")], act);
    edit_table(&fake, &ONLY_ARCHITECTURE);

    let report = fake.stdout_of(&["packets", "verify", "1"]);

    let has = |text: &str| assert!(report.contains(text), "a move: no `{text}` in:\n{report}");
    has("architecture (code-clean-architecture, run ");
    has("yes, and made. greet is a concern of its own.\n  committed ");
    has(
        "after all 2 gating checks passed: caller.txt, greet.sh, lib.sh; +2 -2; outside the job's diff: caller.txt; new files: greet.sh; new files left out: __pycache__/greet.pyc\n  resolved 1 (its word); labelled 0",
    );
    let message = git(&fake, &["log", "-1", "--format=%B", "super-code/1/merged"]);
    assert!(
        message.contains("Outside the job's diff: caller.txt (moves: lib.sh -> greet.sh).\nNew files: greet.sh.\n"),
        "the commit names the move: {message}"
    );
    assert_eq!(
        git(&fake, &["show", "super-code/1/merged:caller.txt"]),
        "source greet.sh\n",
        "the caller outside the job is updated"
    );

    // A change not worth making is labelled, and its brief written.
    let act = r#"
case "$prompt" in
  *"Answer one question"*)
    printf '# SMELL: greet and shout belong apart; too small a gain for a move now.\n' >> lib.sh
    printf '# Brief\n\nSplit lib.sh.\n' > "$(dirname "$record")/architecture-brief.md"
    echo '{"answer":"yes","reasons":["lib.sh holds two concerns."]}' > "$record" ;;
esac
"#;
    let fake = merged_with(&[], act);
    edit_table(&fake, &ONLY_ARCHITECTURE);

    let report = fake.stdout_of(&["packets", "verify", "1"]);

    let has = |text: &str| {
        assert!(
            report.contains(text),
            "a labelled change: no `{text}` in:\n{report}"
        )
    };
    has("yes. lib.sh holds two concerns.\n  Labelled, not made: the design brief is ");
    has("architecture-brief.md. Start it as a new `/super-code` job with that brief.\n");
    has("labelled 1 (from the diff)\n    lib.sh:8 # SMELL: greet and shout belong apart;");
    assert!(
        fake.project_file(".super-code/jobs/1/clean/architecture-brief.md")
            .is_file(),
        "the brief is written"
    );
}

#[test]
fn a_small_change_gets_one_run_and_a_lens_is_kept_only_when_its_commit_keeps_the_rules() {
    let fake = merged();
    let early = fake.super_code(&["clean", "1"]).assert().code(1);
    assert!(
        stderr_of(early.get_output()).contains("it has no validated commit"),
        "clean before verify"
    );

    let report = fake.stdout_of(&["packets", "verify", "1"]);
    let calls = fake.calls();
    let again = fake.stdout_of(&["clean", "1"]);
    let twice = fake
        .super_code(&["packets", "verify", "1"])
        .assert()
        .code(1);

    assert!(
        report.contains("fewer than 50, so one run of code-clean-small took the place"),
        "a small change: {report}"
    );
    assert!(
        report.contains("changed nothing; new files left out: new.txt\n  resolved: not recorded"),
        "a small change: {report}"
    );
    assert!(
        report.contains("Not pushed: the repository has no remote."),
        "a small change: {report}"
    );
    assert_eq!(fake.calls(), calls, "a recorded step is not run again");
    assert!(
        again.contains("\n\nClean-up of job 1"),
        "a second clean reports again: {again}"
    );
    assert!(
        stderr_of(twice.get_output()).contains("run `super-code clean 1` to resume"),
        "verify twice"
    );

    // A lens that breaks a must is resumed once with the failure.
    let act = r#"
case "$prompt" in
  *"super-code checked your work"*) echo hello > out.txt ;;
  *"This change is small"*) echo bye > out.txt; grep -v unused lib.sh > lib.tmp; mv lib.tmp lib.sh ;;
esac
"#;
    let fake = merged_with(&[], act);

    let report = fake.stdout_of(&["packets", "verify", "1"]);

    assert!(
        report.contains("after one retry, committed "),
        "a resumed lens: {report}"
    );
    let retry = fs::read_to_string(fake.project_file(".super-code/jobs/1/clean/small-retry.md"))
        .expect("the retry's prompt");
    assert!(
        retry.contains("o1 M1 (`grep -q hello out.txt`): exit 1 (expected 0)"),
        "a lens that breaks a must is resumed once with the failure: {retry}"
    );
    assert_eq!(
        git(&fake, &["show", "super-code/1/merged:out.txt"]),
        "hello\n",
        "the retry's fix is kept"
    );
    assert!(
        !git(&fake, &["show", "super-code/1/merged:lib.sh"]).contains("unused"),
        "the retried lens's work is kept"
    );

    // The gate judges what is committed, not a new file the lens may not add.
    // out.txt becomes a link to a new file, which this lens may not add: the
    // must passes only while that file is in the tree.
    let act = r#"
case "$prompt" in
  *"This change is small"*) echo hello > real.txt; rm out.txt; ln -s real.txt out.txt ;;
esac
"#;
    let fake = merged_with(&[], act);

    let report = fake.stdout_of(&["packets", "verify", "1"]);

    assert!(
        report.contains("discarded: after one retry, still: o1 M1 (`grep -q hello out.txt`)"),
        "must passes only while that file is in the tree: {report}"
    );
    let retry = fs::read_to_string(fake.project_file(".super-code/jobs/1/clean/small-retry.md"))
        .expect("the retry's prompt");
    assert!(
        retry.contains("removed before the checks ran: real.txt"),
        "must passes only while that file is in the tree: {retry}"
    );
    assert_eq!(
        git(&fake, &["show", "super-code/1/merged:out.txt"]),
        "hello\n",
        "a change that needs a file left out of the commit is not kept"
    );

    // A lens may delete a file the job added, but not change or add one outside the job.
    let act = r#"
case "$prompt" in
  *"Your lens is pruning"*|*"super-code checked your work"*)
    rm -f lib.sh; echo changed >> kept.txt; echo x > extra.txt; git add extra.txt ;;
esac
"#;
    let fake = merged_with(&[], act);
    edit_table(
        &fake,
        &[
            ("small_below: 50", "small_below: 1"),
            (
                "    - { lens: ergonomics, purpose: code-clean-ergonomics }\n",
                "",
            ),
            (
                "    - { lens: architecture, purpose: code-clean-architecture }\n",
                "",
            ),
            ("    - { lens: tests, purpose: code-clean-tests }\n", ""),
            (
                "    - { lens: commenting, purpose: code-clean-commenting }\n",
                "",
            ),
            (
                "  audit: { purpose: code-clean-audit, fix: freehand }\n",
                "",
            ),
        ],
    );
    let report = fake.stdout_of(&["packets", "verify", "1"]);
    let retry = fs::read_to_string(fake.project_file(".super-code/jobs/1/clean/prune-retry.md"))
        .expect("the retry's prompt");
    for fault in [
        "changes kept.txt, which the job did not change",
        "adds extra.txt, a file the job did not make",
    ] {
        assert!(
            retry.contains(fault),
            "a lens out of its scope: no `{fault}` in:\n{retry}"
        );
    }
    assert!(
        report.contains(
            "The prune clean-up's work was not kept: discarded: after one retry, still: "
        ),
        "a lens out of its scope is discarded:\n{report}"
    );
    assert!(
        !report.contains("deletes lib.sh"),
        "a lens may delete a file the job added:\n{report}"
    );
    assert!(
        git(&fake, &["show", "super-code/1/merged:lib.sh"]).contains("greet"),
        "the lens's work out of scope is not kept"
    );
}
