//! Provides the tests of the clean-up after the validated commit — one orchestrator plans
//! the concerns, keeps a change only through `clean keep`, and ends each concern with an
//! outcome inside its limits — to support a clean-up held by program so that only a
//! change that keeps every limit is committed, and every concern is accounted for.

use std::fs;

use crate::support::job::{
    VALIDATION, act, edit_table, finish, finish_in, git, started, with_remote,
};
use crate::support::{Fake, stderr_of};

const LIB: &str = "\
# Greets the person.
greet() { echo hello; }

# SMELL: reads a global that the caller sets.
shout() { echo \"$LOUD\"; }

unused() { echo never; }
";

/// A job merged and ready for `verify`, with lib.sh added by o1.
fn merged_with(base: &[(&str, &str)]) -> Fake {
    let (fake, packets) = started(VALIDATION, base);
    fs::write(packets[0].1.join("lib.sh"), LIB).expect("lib");
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    fake.stdout_of(&["packets", "merge", "1"]);
    fake
}

#[test]
fn each_concern_ends_with_an_outcome_and_only_a_change_inside_the_limits_is_kept() {
    let fake = merged_with(&[("kept.txt", "kept\n")]);
    fake.install_super_skills();
    let log = fake.path("keeps.log");
    let orchestrator = format!(
        r#"
    keep() {{ super-code clean keep "$@" >> '{log}' 2>&1 || echo "exit $?" >> '{log}'; }}
    super-code clean plan "prune, ergonomics, smells, tests; freehand; prune by one tier-small agent" --concerns prune,ergonomics,smells,tests,review
    super-code run --tier small --label lingers "Linger." > /dev/null 2>&1 &
    until super-code watch --once | grep -q 'label=lingers .*status=running'; do sleep 0.2; done
    super-code run --tier small --skills audit-smells-kit --role candidate --why "one small prune" "Remove the unused function of lib.sh." > /dev/null
    keep --concern prune --message "Remove the unused function."
    super-code clean outcome prune done
    echo changed > kept.txt
    keep --concern ergonomics --message "Say it plainly."
    echo changed > kept.txt
    keep --concern ergonomics --message "Say it plainly." --outside kept.txt
    super-code clean outcome ergonomics done
    grep -v SMELL lib.sh > lib.tmp; mv lib.tmp lib.sh
    keep --concern smells --message "Drop the label."
    super-code clean outcome smells not-done --reason "the flagged code must stay"
    echo broken > out.txt
    keep --concern tests --message "Break it."
    super-code clean outcome review nothing"#,
        log = log.display()
    );
    // One agent is still at work when its orchestrator ends.
    let agent = "    case \"$prompt\" in *Linger.*) sleep 300 ;; esac
    grep -v unused lib.sh > lib.tmp; mv lib.tmp lib.sh";
    act(&fake, &orchestrator, agent);
    with_remote(&fake);
    edit_table(&fake, &[("apply: ask", "apply: commit")]);

    let report = fake.stdout_of(&["packets", "verify", "1"]);

    let has = |text: &str| assert!(report.contains(text), "no `{text}` in:\n{report}");
    has(" and cost not reported over 3 run(s).\n");
    assert!(report.starts_with("NOT DONE: 8 thing(s)"), "{report}");
    has(
        "  - Stopped: 1 agent run(s) were still at work when the clean-up orchestrator ended (run ",
    );
    assert_eq!(
        fake.stdout_of(&["watch", "--once"]),
        "",
        "the run left at work is stopped"
    );
    has("  - Concern not done: tests. Reason: no outcome recorded\n");
    has("  - Concern not done: smells. Reason: the flagged code must stay\n");
    has(
        "  - Change not kept (smells): removes the flag `# SMELL: reads a global that the caller sets.` at lib.sh:4 while the code it flags stays",
    );
    has("  - Change not kept (tests): o1 M1 (`grep -q hello out.txt`): exit 1 (expected 0)");
    has("; it started 2 agent run(s)\n");
    has("plan: prune, ergonomics, smells, tests; freehand; prune by one tier-small agent\n");
    has("keep-1 (prune): committed ");
    has(
        "keep-2 (ergonomics): discarded changes kept.txt, which the job did not change; name it with --outside to keep it\n",
    );
    has("concern review: nothing\n");
    has(
        "concern architecture: not-applicable: prune, ergonomics, smells, tests; freehand; prune by one tier-small agent\n",
    );
    assert_eq!(
        git(&fake, &["ls-remote", "--heads", "origin"]),
        "",
        "no implicit push"
    );
    has("Applied: 3 commit(s) on your branch ");
    // The job's tree and branch are removed at its end, so the report names neither,
    // and names each commit as the person's branch holds it.
    let on_branch = |commit: &str| git(&fake, &["rev-parse", commit]).trim().to_owned();
    has(&format!(
        "keep-3 (ergonomics): committed {}: ",
        &on_branch("HEAD")[..10]
    ));
    has(&format!(
        "\nCommitted: {}, now on your branch.\n",
        on_branch("HEAD~2")
    ));
    has("\nJob 1\nOrchestrators: ");
    assert!(
        !report.contains("super-code/1/merged") && !report.contains("-super-code/1"),
        "{report}"
    );
    let kept = fs::read_to_string(&log).expect("the keeps' output");
    assert!(
        kept.contains(
            "super-code discarded the change, and the worktree is back at HEAD: changes kept.txt"
        ),
        "{kept}"
    );
    assert_eq!(
        kept.lines().filter(|line| *line == "exit 1").count(),
        3,
        "{kept}"
    );

    let subjects = git(&fake, &["log", "--format=%s", "HEAD"]);
    assert!(
        subjects.starts_with("Say it plainly.\nRemove the unused function.\nWrite out.txt.\n"),
        "each commit is named by what changed:\n{subjects}"
    );
    let message = git(&fake, &["log", "-1", "--format=%B", "HEAD"]);
    assert!(
        message.starts_with(
            "Say it plainly.\n\nsuper-code clean-up of job 1, concern ergonomics.\nFiles: \
             kept.txt. Lines: +1 -1.\nOutside the job's diff: kept.txt.\n"
        ),
        "{message}"
    );
    let lib = git(&fake, &["show", "HEAD:lib.sh"]);
    assert!(
        lib.contains("# SMELL: reads a global") && !lib.contains("unused"),
        "{lib}"
    );
    assert_eq!(git(&fake, &["show", "HEAD:out.txt"]), "hello\n");
    // A kept change names the runs whose work it holds and its lines; a skill a
    // concern lists is recorded as the concern's.
    let store = rusqlite::Connection::open(fake.path("store/runs.db")).expect("store");
    let keep: (String, i64, i64, String) = store
        .query_row(
            "SELECT runs, added, removed, (SELECT skills_from || ' ' || role || ' ' || why \
             FROM run WHERE id = json_extract(runs, '$[0]')) FROM clean_step \
             WHERE step = 'keep-1'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("the first keep");
    assert!(
        keep.0.starts_with('[')
            && keep.0.matches(',').count() == 0
            && keep.1 == 0
            && keep.2 == 1
            && keep.3 == "concern candidate one small prune",
        "keep-1: runs, lines, and its agent's skills' source, role and why: {keep:?}"
    );

    // A job whose files all sit in app/: a change that adds a file elsewhere is
    // discarded whole, not committed without the file its must was checked with.
    let validation = VALIDATION.replace("grep -q hello out.txt", "sh app/out.sh | grep -q hello");
    let (fake, packets) = started(&validation, &[]);
    for (packet, work) in ["o1", "o2"].iter().zip(&packets) {
        finish_in(
            &fake,
            packet,
            work,
            "app/out.sh",
            "# Says hello.\necho hello\n",
        );
    }
    fake.stdout_of(&["packets", "merge", "1"]);
    let log = fake.path("keeps.log");
    let orchestrator = format!(
        r#"
    mkdir -p lib; printf '# Has the word.\necho hello\n' > lib/word.sh
    printf '# Says hello.\nsh lib/word.sh\n' > app/out.sh
    super-code clean keep --concern architecture --message "Move the word." >> '{log}' 2>&1
    mkdir -p lib; printf '# Has the word.\necho hello\n' > lib/word.sh
    printf '# Says hello.\nsh lib/word.sh\n' > app/out.sh
    super-code clean keep --concern architecture --message "Move the word." --outside lib/word.sh >> '{log}' 2>&1"#,
        log = log.display()
    );
    act(&fake, &orchestrator, "");
    fake.stdout_of(&["packets", "verify", "1"]);
    let kept = fs::read_to_string(&log).expect("the keeps' output");
    assert!(
        kept.contains(
            "adds lib/word.sh outside the folders of the job's files; name each with --outside to keep it"
        ) && kept.contains("\nkept "),
        "{kept}"
    );
    let files = git(
        &fake,
        &["ls-tree", "-r", "--name-only", "super-code/1/result"],
    );
    assert!(files.contains("lib/word.sh\n"), "{files}");
    assert_eq!(
        git(&fake, &["log", "--format=%s", "super-code/1/result"])
            .matches("Move the word.")
            .count(),
        1,
        "only the change whose new file was named is committed"
    );
}

/// A runner of `name fn a b = want` tests in tests/**/*.bats, with an optional
/// name filter. It writes LCOV of calc.sh to `$SUPER_CODE_COVERAGE`: a
/// function's line is run when a test calls it.
const COVER: &str = r#"[ -f calc.sh ] && . ./calc.sh
status=0; ran=""
for file in tests/*.bats; do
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
fn a_change_that_removes_tests_is_kept_only_while_every_line_they_ran_is_still_run() {
    let validation = VALIDATION.replace(
        "negotiable:",
        "  - id: M2\n    check: \"sub subtracts.\"\n    run: sh cover.sh subtracts\nnegotiable:",
    );
    let (fake, packets) = started(&validation, &[("cover.sh", COVER)]);
    let tree = &packets[0].1;
    fs::write(
        tree.join("calc.sh"),
        "# Adds and subtracts.\nadd() { echo $(($1 + $2)); }\nsub() { echo $(($1 - $2)); }\n",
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
    let log = fake.path("keeps.log");
    // The project is a plain layout: no rule matches it until tests/__init__.py is there.
    let orchestrator = format!(
        r#"
    printf '@test "adds" add 1 2 = 3\n@test "subtracts" sub 5 3 = 2\n' > tests/calc.bats
    super-code clean keep --concern tests --message "Drop the repeat." >> '{log}' 2>&1
    : > tests/__init__.py
    printf '@test "adds" add 1 2 = 3\n@test "adds_again" add 2 2 = 4\n' > tests/calc.bats
    super-code clean keep --concern tests --message "Drop sub's test." >> '{log}' 2>&1
    : > tests/__init__.py
    printf '@test "adds" add 1 2 = 3\n@test "subtracts" sub 5 3 = 2\n' > tests/calc.bats
    super-code clean keep --concern tests --message "Drop the repeat." >> '{log}' 2>&1
    super-code clean outcome tests done"#,
        log = log.display()
    );
    act(&fake, &orchestrator, "");
    // The suite of this project in place of the shipped rule's own, for the same layout.
    edit_table(
        &fake,
        &[
            ("apply: ask", "apply: commit"),
            (
                "when: tests/__init__.py, run: 'python3 -m coverage run -m unittest discover -s tests -t . && python3 -m coverage lcov -o \"$SUPER_CODE_COVERAGE\"' }",
                "when: tests/__init__.py, run: 'sh cover.sh' }",
            ),
        ],
    );

    let report = fake.stdout_of(&["packets", "verify", "1"]);

    let kept = fs::read_to_string(&log).expect("the keeps' output");
    for text in [
        "removes tests/calc.bats::adds_again; no rule of clean.tests.coverage matches this \
         project: add `- { when: <a file of the project>, run: '<the suite, writing LCOV to \
         $SUPER_CODE_COVERAGE>' }` there in config-orchestration.yaml",
        "removes the test tests/calc.bats::subtracts, which a must runs by name",
        "removes tests/calc.bats::subtracts, and 1 line(s) a test ran before are run by no test now: calc.sh:3",
        "kept ",
    ] {
        assert!(kept.contains(text), "no `{text}` in:\n{kept}");
    }
    assert!(report.contains("keep-3 (tests): committed "), "{report}");
    let message = git(&fake, &["log", "-1", "--format=%B", "HEAD"]);
    assert!(
        message.contains("Tests in the job's and the change's files: 3 -> 2. Removed: tests/calc.bats::adds_again. Coverage by `sh cover.sh`: no line lost."),
        "{message}"
    );
}

#[test]
fn the_plan_takes_the_tables_concerns_and_the_policy_and_runs_inside_its_limits() {
    let fake = merged_with(&[]);
    let count = fake.path("orchestrators");
    let log = fake.path("refusals.log");
    let orchestrator = format!(
        r#"
    echo started >> '{count}'
    super-code clean plan "every concern: nothing to do"
    say() {{ "$@" >> '{log}' 2>&1 || echo "exit $?" >> '{log}'; }}
    say super-code run --tier small "one"
    say super-code run --tier small "two"
    say super-code clean outcome prune not-done
    say super-code clean outcome no-such done
    for concern in prune ergonomics architecture tests commenting smells review docs; do
      super-code clean outcome $concern nothing
    done
    super-code watch --once >> '{log}'"#,
        count = count.display(),
        log = log.display()
    );
    act(&fake, &orchestrator, "");
    edit_table(
        &fake,
        &[
            ("  max_runs: 12", "  max_runs: 1"),
            // The job's branch stays, so a command that comes after its end is still judged.
            ("apply: ask", "apply: none"),
            (
                "  minutes: 60",
                "    - title: docs\n      description: The README says how to greet.\n  minutes: 60",
            ),
        ],
    );
    fs::write(
        fake.project_file(".super-code/policy.md"),
        "Prefer one agent for a small change.\n",
    )
    .expect("policy");

    let report = fake.stdout_of(&["packets", "verify", "1"]);
    let again = fake.stdout_of(&["clean", "1"]);
    let outside = fake
        .super_code(&["clean", "plan", "mine"])
        .env("SUPER_CODE_JOB", "1")
        .assert()
        .failure();

    let prompt = fs::read_to_string(fake.project_file(".super-code/jobs/1/clean/orchestrator.md"))
        .expect("the orchestrator's prompt");
    assert!(
        prompt.contains("- `docs`: The README says how to greet. Skills: none listed.\n")
            && prompt.contains(" the musts prove it. Skills: audit-smells-kit.\n")
            && prompt.contains("Skills: test-kinds.\n")
            && prompt.contains(".\nA skill named `audit-` forbids edits: "),
        "a concern's skills, or none listed, then what an audit skill forbids:\n{prompt}"
    );
    assert!(prompt.contains("Agents: at most 1 runs."), "{prompt}");
    assert!(
        prompt.ends_with("Prefer one agent for a small change.\n"),
        "{prompt}"
    );
    let refusals = fs::read_to_string(&log).expect("the refusals");
    for text in [
        "the clean-up has started 1 runs, the most clean.max_runs allows",
        "give the reason the concern is not done",
        "there is no concern `no-such`; the concerns are: prune, ergonomics, architecture, tests, commenting, smells, review, docs",
        "plan=\"every concern: nothing to do\" concerns=prune:nothing,ergonomics:nothing,architecture:nothing,tests:nothing,commenting:nothing,smells:nothing,review:nothing,docs:nothing",
    ] {
        assert!(refusals.contains(text), "no `{text}` in:\n{refusals}");
    }
    assert_eq!(
        refusals.lines().filter(|line| *line == "exit 1").count(),
        3,
        "{refusals}"
    );
    assert!(!report.contains("Concern not done"), "{report}");
    assert!(report.contains("concern docs: nothing\n"), "{report}");
    assert!(again.contains("concern docs: nothing\n"), "{again}");
    assert_eq!(
        fs::read_to_string(&count).expect("count"),
        "started\n",
        "a step recorded is not run again"
    );
    assert!(
        stderr_of(outside.get_output())
            .contains("only the clean-up orchestrator of job 1 records its clean-up"),
        "{}",
        stderr_of(outside.get_output())
    );
}
