//! Tests the clean-up after the validated commit: each lens resolves what it can and
//! labels the rest; its work is committed only when it keeps to its scope and flags and
//! every must still passes; architecture may move code and update callers outside the
//! job; a small change gets one run; and the job's branch is pushed at the end.

use std::fs;

use crate::support::{Fake, stderr_of};
use crate::trees::{finish, git, started_with};

/// The record path a lens's prompt names, for the acts below.
const RECORD: &str = r#"record=$(printf '%s\n' "$prompt" | sed -n 's/^When you end, write to \(.*\):$/\1/p' | head -1)"#;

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
fn merged_with(base: &[(&str, &str)], act: &str) -> Fake {
    let (fake, packets) = started_with(base);
    fs::write(packets[0].1.join("lib.sh"), LIB).expect("lib");
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    fake.stdout_of(&["packets", "merge", "1"]);
    fake.set("act", &format!("prompt=$(cat)\n{RECORD}\n{act}"));
    fake
}

fn merged() -> Fake {
    merged_with(&[], ACT)
}

/// Rewrites the project's orchestration table.
fn edit_table(fake: &Fake, edits: &[(&str, &str)]) {
    let table = fake.config_path("orchestration");
    let mut text = fs::read_to_string(&table).expect("table");
    for (from, to) in edits {
        assert!(text.contains(from), "the table has no `{from}`");
        text = text.replace(from, to);
    }
    fs::write(&table, text).expect("table");
}

/// The table with only the architecture lens and no audit, for every change.
const ONLY_ARCHITECTURE: [(&str, &str); 5] = [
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
        "  audit: { purpose: code-clean-audit, fix: tier-strong }\n",
        "",
    ),
];

/// A bare repository beside the project, as its `origin`.
fn with_remote(fake: &Fake) -> std::path::PathBuf {
    let remote = fake.path("remote.git");
    let made = crate::support::test_git()
        .args(["init", "-q", "--bare"])
        .arg(&remote)
        .status()
        .expect("git");
    assert!(made.success());
    git(
        fake,
        &["remote", "add", "origin", remote.to_str().expect("utf8")],
    );
    remote
}

#[test]
fn each_lens_resolves_or_labels_inside_its_limits_and_the_branch_is_pushed() {
    let fake = merged();
    let remote = with_remote(&fake);
    edit_table(&fake, &[("small_below: 50", "small_below: 1")]);

    let report = fake.stdout_of(&["packets", "verify", "1"]);

    let has = |text: &str| assert!(report.contains(text), "no `{text}` in:\n{report}");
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
    assert!(log.starts_with("super-code clean-up of job 1: audit-fix\nsuper-code clean-up of job 1: commenting\nsuper-code clean-up of job 1: ergonomics\nsuper-code clean-up of job 1: prune\nWrite out.txt.\n"), "{log}");
    let message = git(
        &fake,
        &["log", "-1", "--format=%B", "super-code/1/merged~3"],
    );
    assert!(
        message.contains("Files: lib.sh.\nLines: +0 -1.\nLabels: 0.\n"),
        "{message}"
    );
    let lib = git(&fake, &["show", "super-code/1/merged:lib.sh"]);
    assert!(lib.contains("# SMELL: reads a global") && !lib.contains("unused"));
    let out = git(&fake, &["show", "super-code/1/merged:out.txt"]);
    assert_eq!(out, "hello\n", "the broken fix is not kept");
    let kept = git(&fake, &["show", "super-code/1/merged:kept.txt"]);
    assert_eq!(kept, "kept\n", "a change outside the job is not kept");
    let pushed = crate::support::test_git()
        .args(["rev-parse", &format!("super-code/1-{}", base.trim())])
        .current_dir(&remote)
        .output()
        .expect("git");
    assert_eq!(
        String::from_utf8_lossy(&pushed.stdout),
        git(&fake, &["rev-parse", "super-code/1/merged"])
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
        )
    );
    assert_eq!(git(&fake, &["log", "--format=%s", "HEAD~5"]), "base\n");
    assert!(report.starts_with("NOT DONE: "), "{report}");
    has(
        "  - Flaw not fixed: F1 blocking lib.sh:2 greet says hello. Reason: the fix was not kept: discarded: after one retry",
    );
    has("  - The ergonomics clean-up's work was not kept: discarded: ");
    has("  - Label left in the code (`super-code smells` lists them all): lib.sh:");
    has("Applied: 5 commit(s) on your branch ");
}

#[test]
fn architecture_moves_code_updates_a_caller_outside_the_job_and_adds_a_file() {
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

    let has = |text: &str| assert!(report.contains(text), "no `{text}` in:\n{report}");
    has("architecture (code-clean-architecture, run ");
    has("yes, and made. greet is a concern of its own.\n  committed ");
    has(
        "after all 2 gating checks passed: caller.txt, greet.sh, lib.sh; +2 -2; outside the job's diff: caller.txt; new files: greet.sh; new files left out: __pycache__/greet.pyc\n  resolved 1 (its word); labelled 0",
    );
    let message = git(&fake, &["log", "-1", "--format=%B", "super-code/1/merged"]);
    assert!(
        message.contains("Outside the job's diff: caller.txt (moves: lib.sh -> greet.sh).\nNew files: greet.sh.\n"),
        "{message}"
    );
    assert_eq!(
        git(&fake, &["show", "super-code/1/merged:caller.txt"]),
        "source greet.sh\n"
    );
}

#[test]
fn architecture_labels_a_change_not_worth_making_and_writes_the_brief() {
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

    let has = |text: &str| assert!(report.contains(text), "no `{text}` in:\n{report}");
    has("yes. lib.sh holds two concerns.\n  Labelled, not made: the design brief is ");
    has("architecture-brief.md. Start it as a new `/super-code` job with that brief.\n");
    has("labelled 1 (from the diff)\n    lib.sh:8 # SMELL: greet and shout belong apart;");
    assert!(
        fake.project_file(".super-code/jobs/1/clean/architecture-brief.md")
            .is_file()
    );
}

#[test]
fn a_small_change_gets_one_run_and_a_second_clean_runs_nothing_again() {
    let fake = merged();
    let early = fake.super_code(&["clean", "1"]).assert().code(1);
    assert!(stderr_of(early.get_output()).contains("it has no validated commit"));

    let report = fake.stdout_of(&["packets", "verify", "1"]);
    let calls = fake.calls();
    let again = fake.stdout_of(&["clean", "1"]);
    let twice = fake
        .super_code(&["packets", "verify", "1"])
        .assert()
        .code(1);

    assert!(
        report.contains("fewer than 50, so one run of code-clean-small took the place"),
        "{report}"
    );
    assert!(
        report.contains("changed nothing; new files left out: new.txt\n  resolved: not recorded"),
        "{report}"
    );
    assert!(
        report.contains("Not pushed: the repository has no remote."),
        "{report}"
    );
    assert_eq!(fake.calls(), calls, "a recorded step is not run again");
    assert!(again.contains("\n\nClean-up of job 1"), "{again}");
    assert!(stderr_of(twice.get_output()).contains("run `super-code clean 1` to resume"));
}

#[test]
fn a_lens_that_breaks_a_must_is_resumed_once_with_the_failure() {
    let act = r#"
case "$prompt" in
  *"super-code checked your work"*) echo hello > out.txt ;;
  *"This change is small"*) echo bye > out.txt; grep -v unused lib.sh > lib.tmp; mv lib.tmp lib.sh ;;
esac
"#;
    let fake = merged_with(&[], act);

    let report = fake.stdout_of(&["packets", "verify", "1"]);

    assert!(report.contains("after one retry, committed "), "{report}");
    let retry = fs::read_to_string(fake.project_file(".super-code/jobs/1/clean/small-retry.md"))
        .expect("the retry's prompt");
    assert!(
        retry.contains("o1 M1 (`grep -q hello out.txt`): exit 1 (expected 0)"),
        "{retry}"
    );
    assert_eq!(
        git(&fake, &["show", "super-code/1/merged:out.txt"]),
        "hello\n"
    );
    assert!(!git(&fake, &["show", "super-code/1/merged:lib.sh"]).contains("unused"));
}

#[test]
fn the_gate_judges_what_is_committed_not_a_new_file_the_lens_may_not_add() {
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
        "{report}"
    );
    let retry = fs::read_to_string(fake.project_file(".super-code/jobs/1/clean/small-retry.md"))
        .expect("the retry's prompt");
    assert!(
        retry.contains("removed before the checks ran: real.txt"),
        "{retry}"
    );
    assert_eq!(
        git(&fake, &["show", "super-code/1/merged:out.txt"]),
        "hello\n",
        "a change that needs a file left out of the commit is not kept"
    );
}

/// A runner of `name fn a b = want` tests in tests/**/*.bats, with an optional
/// name filter that passes when nothing matches, as many real runners do. It
/// writes LCOV of calc.sh to `$SUPER_CODE_COVERAGE`: a function's line is run
/// when a test calls it.
const COVER: &str = r#"[ -f calc.sh ] && . ./calc.sh
status=0; ran=""
for file in tests/*.bats tests/*/*.bats; do
  [ -f "$file" ] || continue
  while read -r mark name fn a b eq want; do
    [ "$mark" = "@test" ] || continue
    [ -z "$1" ] || [ "$name" = "\"$1\"" ] || continue
    got=$($fn "$a" "$b")
    [ "$got" = "$want" ] || { echo "FAIL $name: $fn $a $b gave $got"; status=1; }
    ran="$ran $fn"
  done < "$file"
done
{ echo "SF:calc.sh"; n=0
  while IFS= read -r line; do
    n=$((n+1)); case " $ran " in *" ${line%%(*} "*) echo "DA:$n,1" ;; *) echo "DA:$n,0" ;; esac
  done < calc.sh; echo end_of_record; } > "${SUPER_CODE_COVERAGE:-/dev/null}"
exit $status
"#;

#[test]
fn the_tests_lens_keeps_the_fewest_tests_that_still_cover_and_catch_what_they_did() {
    let validation = crate::packets::VALIDATION.replace(
        "negotiable:",
        "  - id: M2\n    check: \"sub subtracts.\"\n    run: sh cover.sh subtracts\nnegotiable:",
    );
    let (fake, packets) = crate::trees::started_job(&validation, &[("cover.sh", COVER)]);
    let tree = &packets[0].1;
    fs::write(
        tree.join("calc.sh"),
        "add() { echo $(($1 + $2)); }\nsub() { echo $(($1 - $2)); }\n",
    )
    .expect("calc");
    fs::create_dir_all(tree.join("tests")).expect("tests");
    fs::write(
        tree.join("tests/calc.bats"),
        "@test \"adds\" add 1 2 = 3\n@test \"adds_again\" add 2 2 = 4\n@test \"subtracts\" sub 5 3 = 2\n",
    )
    .expect("tests");
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    fake.stdout_of(&["packets", "merge", "1"]);
    let record = fake.project_file(".super-code/jobs/1/clean/tests.json");
    // The first try drops the only test of sub, which a must names; the retry
    // keeps it, and merges the two tests of add into one fitness test.
    let act = format!(
        r#"
case "$prompt" in
  *"super-code checked your work"*)
    mkdir -p tests/fitness
    printf '@test "sums_hold" add 1 2 = 3\n' > tests/fitness/sums.bats
    printf '@test "subtracts" sub 5 3 = 2\n' > tests/calc.bats
    echo '{{"removed":[{{"tests":["tests/calc.bats::adds","tests/calc.bats::adds_again"],"caught_by":"tests/fitness/sums.bats::sums_hold","break":{{"file":"calc.sh","line":1,"to":"add() {{ echo 0; }}"}}}}],"kept_unit":[{{"test":"tests/calc.bats::subtracts","why":"only it runs sub"}}],"left":["tests/old.bats::older repeats sums_hold"]}}' > '{record}' ;;
  *"Your lens is tests"*)
    printf '@test "adds" add 1 2 = 3\n' > tests/calc.bats
    echo '{{"removed":[{{"tests":["adds_again","subtracts"],"break":{{"file":"calc.sh","line":1,"to":"add() {{ echo 0; }}"}}}}]}}' > '{record}' ;;
esac
"#,
        record = record.display()
    );
    fake.set("act", &format!("prompt=$(cat)\n{act}"));
    edit_table(
        &fake,
        &[
            ONLY_ARCHITECTURE[0],
            ONLY_ARCHITECTURE[1],
            ONLY_ARCHITECTURE[2],
            ONLY_ARCHITECTURE[3],
            ONLY_ARCHITECTURE[4],
            (
                "    - { lens: architecture, purpose: code-clean-architecture }\n",
                "",
            ),
            (
                "      - { when: package.json,",
                "      - { when: cover.sh, run: 'sh cover.sh' }\n      - { when: package.json,",
            ),
        ],
    );

    let report = fake.stdout_of(&["packets", "verify", "1"]);

    let retry = fs::read_to_string(fake.project_file(".super-code/jobs/1/clean/tests-retry.md"))
        .expect("the retry's prompt");
    for fault in [
        "removes or renames tests/calc.bats::subtracts, which a must's command names",
        "1 line(s) a test ran before are run by no test now: calc.sh:2",
    ] {
        assert!(retry.contains(fault), "no `{fault}` in:\n{retry}");
    }
    let has = |text: &str| assert!(report.contains(text), "no `{text}` in:\n{report}");
    has("after one retry, committed ");
    has(
        "tests in the files of the job and the lens (counted): 3 -> 2; before: integration 0, contract 0, fitness 0, unit 0, other 3; after: integration 0, contract 0, fitness 1, unit 0, other 1\n",
    );
    has(
        "coverage by `sh cover.sh`, lines outside test files: 2 of 2 before, 2 of 2 after; lines run before and not after: 0\n",
    );
    has(
        "breaks run by super-code, each caught: calc.sh:1 (for tests/calc.bats::adds, tests/calc.bats::adds_again; caught by tests/fitness/sums.bats::sums_hold)\n",
    );
    has("unit test kept (its word): tests/calc.bats::subtracts: only it runs sub\n");
    has("left, though it should go (its word): tests/old.bats::older repeats sums_hold");
    assert!(report.starts_with("NOT DONE: "), "{report}");
    has(
        "  - The tests lens left a test that should go (its word): tests/old.bats::older repeats sums_hold\n",
    );
    assert_eq!(
        git(&fake, &["show", "super-code/1/merged:calc.sh"]),
        "add() { echo $(($1 + $2)); }\nsub() { echo $(($1 - $2)); }\n",
        "the break is put back"
    );
    assert_eq!(
        git(
            &fake,
            &["show", "super-code/1/merged:tests/fitness/sums.bats"]
        ),
        "@test \"sums_hold\" add 1 2 = 3\n"
    );
}
