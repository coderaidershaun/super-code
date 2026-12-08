//! Provides the test of the tests lens, which keeps the fewest tests that still cover
//! and catch what the job's tests did, to support a suite that shrinks without losing
//! what it guards so that every removal is held by coverage and by a break that
//! super-code runs itself.

use std::fs;

use super::clean::ONLY_ARCHITECTURE;
use crate::support::job::{VALIDATION, edit_table, finish, git, started};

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
    let validation = VALIDATION.replace(
        "negotiable:",
        "  - id: M2\n    check: \"sub subtracts.\"\n    run: sh cover.sh subtracts\nnegotiable:",
    );
    let (fake, packets) = started(&validation, &[("cover.sh", COVER)]);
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
    assert!(
        report.starts_with("NOT DONE: "),
        "the tests lens: what is not done comes first:\n{report}"
    );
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
        "@test \"sums_hold\" add 1 2 = 3\n",
        "the fitness test is kept"
    );
}
