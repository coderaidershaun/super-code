//! Provides cleanup and coverage scenarios, to support gated changes
//! so that each kept commit passes the checks and accounts for every removed test.

mod standards;

use crate::support::job::{VALIDATION, act, edit_table, started, started_with_mode, with_remote};
use crate::support::{Fake, assert_has, rejected};
use std::fs;

const LIB: &str = "\
# Greets the person.
greet() { echo hello; }

# SMELL: reads a global that the caller sets.
shout() { echo \"$LOUD\"; }

unused() { echo never; }
";

fn merged_with_lib(apply: &str) -> Fake {
    let (fake, packets) = started_with_mode(VALIDATION, &[], apply);
    fs::write(packets[0].1.join("lib.sh"), LIB).unwrap();
    fake.merge_work(&packets, "out.txt", "hello\n");
    fake
}

const REMOVE_RECEIPT: &str =
    "INSERT ON clean_step WHEN NEW.step = 'remove' AND NEW.status = 'removed'";

fn interrupt_cleanup(event: &str) -> Fake {
    let fake = merged_with_lib("commit");
    let db = rusqlite::Connection::open(fake.path("store/runs.db")).unwrap();
    db.execute_batch(&format!(
        "CREATE TRIGGER interrupt BEFORE {event}
         BEGIN SELECT RAISE(ABORT, 'write interrupted'); END;"
    ))
    .unwrap();
    fake.rejects(&["packets", "verify", "1"], "write interrupted");
    db.execute_batch("DROP TRIGGER interrupt").unwrap();
    fake.assert_no_trees();
    fake
}

#[test]
fn applied_cleanup_recovers_after_the_merged_tree_is_gone() {
    for (event, detail) in [
        (REMOVE_RECEIPT, "were already gone when cleanup resumed"),
        (
            "UPDATE OF status ON job WHEN NEW.status = 'finished'",
            "Removed: 3 worktree(s)",
        ),
    ] {
        let fake = interrupt_cleanup(event);
        let status = || fake.query::<String>("SELECT status FROM job WHERE id = '1'");
        assert_eq!(status(), ["cleaning"]);
        let calls = fake.calls();
        let tip = fake.git("rev-parse HEAD");
        let report = fake.stdout_of(&["clean", "1"]);
        assert_has(
            &report,
            &[
                "Label left in the code",
                "lib.sh:4",
                &format!("from the validated commit {}", &tip[..10]),
                "Applied: 1 commit(s) on your branch",
                detail,
            ],
        );
        assert_eq!(report.matches("Removed: ").count(), 1);
        assert_eq!(status(), ["finished"]);
        assert_eq!(fake.read_job("clean-report.md"), report);
        assert_eq!(fake.stdout_of(&["clean", "1"]), report);
        assert_eq!(fake.calls(), calls);
        assert_eq!(fake.git("rev-parse HEAD"), tip);
        fake.assert_no_trees();
    }
}

#[test]
fn pending_removal_cannot_override_a_stop_another_mode_or_explicit_removal() {
    let fake = interrupt_cleanup(REMOVE_RECEIPT);
    let db = rusqlite::Connection::open(fake.path("store/runs.db")).unwrap();
    db.execute_batch("UPDATE job SET status = 'stopped'")
        .unwrap();
    fake.rejects(&["clean", "1"], "the job has stopped");
    db.execute_batch("UPDATE job SET status = 'cleaning', apply_mode = 'none'")
        .unwrap();
    fake.rejects(&["clean", "1"], "cannot confirm the applied cleanup");
    db.execute_batch("UPDATE job SET apply_mode = 'commit'")
        .unwrap();
    fake.packets("remove");
    fake.rejects(&["clean", "1"], "explicitly removed");
    assert_eq!(fake.query::<String>("SELECT status FROM job"), ["removed"]);
}

// Capture decisions in the private vendor state, outside the files under review.
#[track_caller]
fn verify(fake: &Fake, script: &str, agent: &str, failures: usize) -> (String, String) {
    let log = r#"exec >> "$FAKE_STATE/decisions" 2>&1
        say() { "$@" || echo "exit $?"; }
        keep() { say super-code clean keep "$@"; }"#;
    act(fake, &format!("{log}\n{script}"), agent);
    let report = fake.packets("verify");
    let decisions = fake.read_state("decisions");
    let exits = decisions.lines().filter(|line| *line == "exit 1").count();
    assert_eq!(exits, failures, "{decisions}");
    (report, decisions)
}

#[test]
fn only_permitted_changes_are_kept_and_linked_to_their_agent() {
    let fake = merged_with_lib("commit");
    fake.install_super_skills();
    with_remote(&fake);
    let orchestrator = r#"
    super-code clean plan "prune, ergonomics, smells, tests; freehand; prune by one tier-small agent" --concerns prune,ergonomics,smells,tests,review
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
    super-code clean outcome review nothing
    super-code run --tier small --label lingers "Linger." > /dev/null 2>&1 &
    until super-code watch --once | grep -q 'label=lingers .*status=running'; do sleep 0.2; done"#;
    let agent = r#"case "$prompt" in *Linger.*) sleep 300 ;; esac
        grep -v unused lib.sh > lib.tmp; mv lib.tmp lib.sh"#;
    let (report, kept) = verify(&fake, orchestrator, agent, 3);
    assert!(report.starts_with("NOT DONE: 8 thing(s)"), "{report}");
    let head = fake.git("rev-parse HEAD");
    let validated = fake.git("rev-parse HEAD~2");
    assert_has(
        &report,
        &[
            " and cost not reported over 3 run(s).\n",
            "  - Stopped: 1 agent run(s) were still at work when the clean-up orchestrator ended (run ",
            "  - Concern not done: tests. Reason: no outcome recorded\n",
            "  - Concern not done: smells. Reason: the flagged code must stay\n",
            "  - Change not kept (smells): removes the flag `# SMELL: reads a global that the caller sets.` at lib.sh:4 while the code it flags stays",
            "  - Change not kept (tests): o1 M1 (`grep -q hello out.txt`): exit 1 (expected 0)",
            "; it started 2 agent run(s)\n",
            "plan: prune, ergonomics, smells, tests; freehand; prune by one tier-small agent\n",
            "keep-1 (prune): committed ",
            "keep-2 (ergonomics): discarded changes kept.txt, which the job did not change; name it with --outside to keep it\n",
            "concern review: nothing\n",
            "Not applicable in this plan: architecture, commenting.\n",
            "Applied: 3 commit(s) on your branch ",
            "\nJob 1\nOrchestrators: ",
            &format!("keep-3 (ergonomics): committed {}: ", &head[..10]),
            &format!("\nCommitted: {}, now on your branch.\n", validated.trim()),
        ],
    );
    assert_eq!(report.matches("prune by one tier-small agent").count(), 1);
    assert!(!report.contains("super-code/1/merged") && !report.contains("-super-code/1"));
    assert_eq!(fake.stdout_of(&["watch", "--once"]), "", "lingering agent");
    assert_eq!(fake.git("ls-remote --heads origin"), "", "implicit push");
    assert_has(
        &kept,
        &["super-code discarded the change, and the worktree is back at HEAD: changes kept.txt"],
    );

    let subjects = "Say it plainly.\nRemove the unused function.\nWrite out.txt.\n";
    assert_eq!(fake.git("log -3 --format=%s"), subjects);
    let message = fake.git("log -1 --format=%B");
    assert!(
        message.starts_with(
            "Say it plainly.\n\nsuper-code clean-up of job 1, concern ergonomics.\nFiles: \
             kept.txt. Lines: +1 -1.\nOutside the job's diff: kept.txt.\n"
        ),
        "{message}"
    );
    let lib = fake.git("show HEAD:lib.sh");
    assert!(lib.contains("# SMELL: reads a global") && !lib.contains("unused"));
    assert_eq!(fake.git("show HEAD:out.txt"), "hello\n");
    let keep = fake.query::<String>(
        "SELECT json_array(json_array_length(c.runs),c.added,c.removed,r.skills_from,r.role,r.why)
        FROM clean_step c JOIN run r ON r.id=json_extract(c.runs, '$[0]') WHERE c.step='keep-1'",
    );
    assert_eq!(keep, [r#"[1,0,1,"concern","candidate","one small prune"]"#]);
}

#[test]
fn outside_files_require_explicit_inclusion_before_any_part_is_committed() {
    let validation = VALIDATION.replace("grep -q hello out.txt", "sh app/out.sh | grep -q hello");
    let (fake, packets) = started(&validation, &[]);
    fake.merge_work(&packets, "app/out.sh", "# Says hello.\necho hello\n");
    let script = r#"
        move_word() {
            mkdir -p lib; printf '# Has the word.\necho hello\n' > lib/word.sh
            printf '# Says hello.\nsh lib/word.sh\n' > app/out.sh
            keep --concern architecture --message "Move the word." "$@"
        }
        move_word
        move_word --outside lib/word.sh"#;
    let (_, kept) = verify(&fake, script, "", 1);
    assert_has(
        &kept,
        &[
            "adds lib/word.sh outside the folders of the job's files; name each with --outside to keep it",
            "\nkept ",
        ],
    );
    let files = fake.git("ls-tree -r --name-only super-code/1/result");
    assert_has(&files, &["lib/word.sh\n"]);
    let log = fake.git("log --format=%s super-code/1/result");
    assert_eq!(log.matches("Move the word.").count(), 1);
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
    let (fake, packets) = started_with_mode(&validation, &[("cover.sh", COVER)], "commit");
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
    fake.merge_work(&packets, "out.txt", "hello\n");
    // The first removal has no matching coverage rule.
    let script = r#"
        drop_test() {
            grep -v "$1" tests/calc.bats > reduced && mv reduced tests/calc.bats
            keep --concern tests --message "$2"
        }
        drop_test adds_again "Drop the repeat."
        : > tests/coverage.enabled
        drop_test subtracts "Drop sub's test."
        : > tests/coverage.enabled
        drop_test adds_again "Drop the repeat."
        super-code clean outcome tests done"#;
    let rule = "    coverage:\n      - { when: tests/coverage.enabled, run: 'sh cover.sh' }";
    edit_table(&fake, &[("    coverage:", rule)]);

    let (report, kept) = verify(&fake, script, "", 2);
    assert_has(
        &kept,
        &[
            "removes tests/calc.bats::adds_again; no rule of clean.tests.coverage matches this \
         project: add `- { when: <a file of the project>, run: '<the suite, writing LCOV to \
         $SUPER_CODE_COVERAGE>' }` there in config-orchestration.yaml",
            "removes the test tests/calc.bats::subtracts, which a must runs by name",
            "removes tests/calc.bats::subtracts, and 1 line(s) a test ran before are run by no test now: calc.sh:3",
            "kept ",
        ],
    );
    assert_has(&report, &["keep-3 (tests): committed "]);
    let message = fake.git("log -1 --format=%B");
    assert_has(
        &message,
        &[
            "Tests in the job's and the change's files: 3 -> 2. Removed: tests/calc.bats::adds_again. Coverage by `sh cover.sh`: no line lost.",
        ],
    );
}

#[test]
fn the_plan_respects_configured_concerns_policy_and_run_limits() {
    let fake = merged_with_lib("none");
    let script = r#"
    echo started >> "$FAKE_STATE/orchestrators"
    super-code clean plan "every concern: nothing to do"
    say super-code run --tier small "one"
    say super-code run --tier small "two"
    say super-code clean outcome prune not-done
    say super-code clean outcome no-such done
    for concern in prune ergonomics architecture tests commenting smells review docs; do
      super-code clean outcome $concern nothing
    done
    super-code watch --once"#;
    let docs = "    - title: docs\n      description: The README says how to greet.\n  minutes: 60";
    edit_table(
        &fake,
        &[("max_runs: 12", "max_runs: 1"), ("  minutes: 60", docs)],
    );
    let policy = "Prefer one agent for a small change.\n";
    fake.write(".super-code/policy.md", policy);
    let (report, refusals) = verify(&fake, script, "", 3);
    let again = fake.stdout_of(&["clean", "1"]);
    let prompt = fake.read_job("clean/orchestrator.md");
    assert_has(
        &prompt,
        &[
            "- `docs`: The README says how to greet. Skills: none listed.\n",
            " the musts prove it. Skills: audit-smells-kit.\n",
            "Skills: test-kinds.\n",
            ".\nA skill named `audit-` forbids edits: ",
            "Agents: at most 1 runs.",
        ],
    );
    assert!(prompt.ends_with(policy));
    assert_has(
        &refusals,
        &[
            "the clean-up has started 1 runs, the most clean.max_runs allows",
            "give the reason the concern is not done",
            "there is no concern `no-such`; the concerns are: prune, ergonomics, architecture, tests, commenting, smells, review, docs",
            "plan=\"every concern: nothing to do\" concerns=prune:nothing,ergonomics:nothing,architecture:nothing,tests:nothing,commenting:nothing,smells:nothing,review:nothing,docs:nothing",
        ],
    );
    assert!(!report.contains("Concern not done"));
    for text in [report, again] {
        assert_has(&text, &["concern docs: nothing\n"]);
    }
    assert_eq!(fake.read_state("orchestrators"), "started\n");
    let mut outside = fake.super_code(&["clean", "plan", "mine"]);
    outside.env("SUPER_CODE_JOB", "1");
    rejected(
        outside,
        "only the clean-up orchestrator of job 1 records its clean-up",
    );
}

#[test]
fn keeping_waits_for_the_writer_and_unsubmitted_binary_edits_remain_recoverable() {
    let fake = merged_with_lib("commit");
    let script = r#"
    super-code run --tier small "draft" > /dev/null 2>&1 &
    worker=$!
    until test -f "$FAKE_STATE/written"; do kill -0 "$worker" || exit 1; sleep 0.1; done
    keep --concern prune --message "Do not keep before completion." --outside draft.bin
    say super-code run --tier small "second writer"
    touch "$FAKE_STATE/release"
    wait "$worker""#;
    let worker = r#"case "$prompt" in
        *draft*) printf '\000\001\002' > draft.bin
            touch "$FAKE_STATE/written"
            until test -f "$FAKE_STATE/release"; do sleep 0.1; done ;;
    esac"#;
    let (report, decisions) = verify(&fake, script, worker, 2);
    assert_has(&decisions, &["still writing", "already"]);
    assert!(!fake.project_file("draft.bin").exists());
    assert_has(
        &report,
        &["Unsubmitted edits are saved", "unsubmitted-3.patch"],
    );
    let patch = fake.job_file("clean/unsubmitted-3.patch");
    crate::support::job::git(&fake, &["apply", "--check", patch.to_str().unwrap()]);
    crate::support::job::git(&fake, &["apply", patch.to_str().unwrap()]);
    assert_eq!(fs::read(fake.project_file("draft.bin")).unwrap(), [0, 1, 2]);
}

#[test]
fn a_resumed_cleanup_counts_completed_workers_and_links_them_to_their_change() {
    let fake = merged_with_lib("commit");
    edit_table(&fake, &[("max_runs: 12", "max_runs: 1")]);
    fake.set(
        "quota",
        r#"{"type":"result","is_error":true,"result":"rate limit exceeded","session_id":"c"}"#,
    );
    let first = r#"
        super-code run --tier small "Prepare the edit" >/dev/null
        cp "$FAKE_STATE/quota" "$FAKE_STATE/stdout-${FAKE_CALL##*-}""#;
    act(&fake, first, "echo next >> out.txt");
    fake.rejects(&["packets", "verify", "1"], "capacity");
    let mut stale = fake.super_code(&["clean", "plan", "stale"]);
    stale.env("SUPER_CODE_RUN", "3").env("SUPER_CODE_JOB", "1");
    rejected(stale, "only the clean-up orchestrator");
    let next = r#"
        super-code run --tier small "Extra" > "$FAKE_STATE/extra" 2>&1
        super-code clean keep --concern ergonomics --message "Keep the previous edit" > "$FAKE_STATE/kept" 2>&1"#;
    act(&fake, next, "echo unexpected >> out.txt");
    let report = fake.stdout_of(&["clean", "1"]);
    assert_has(
        &fake.read_state("extra"),
        &["the most clean.max_runs allows"],
    );
    assert_has(&report, &["runs 3, 5", "it started 1 agent run(s)"]);
    assert_eq!(fake.read("out.txt"), "hello\nnext\n");
    assert_eq!(
        fake.query::<String>("SELECT runs FROM clean_step WHERE step='keep-1'"),
        ["[4]"]
    );
}

#[test]
fn cleanup_successors_inherit_worker_notes_and_only_the_active_owner_can_continue() {
    let fake = merged_with_lib("commit");
    fake.set(
        "quota",
        r#"{"type":"result","is_error":true,"result":"usage limit reached","session_id":"owner"}"#,
    );
    fake.set("hold", "");
    act(
        &fake,
        r#"
        super-code run --tier small "Review the change" >/dev/null
        cp "$FAKE_STATE/quota" "$FAKE_STATE/stdout-${FAKE_CALL##*-}""#,
        "true",
    );
    let mut verify = fake.spawn_super_code(&["packets", "verify", "1"]);
    let sessions = || crate::support::events(&fake.stdout_of(&["sessions", "1"]));
    crate::support::wait_until("cleanup worker session", || sessions().len() == 4);
    fake.stdout_of(&["message", "4", "Check the import path."]);
    fake.release();
    assert_eq!(verify.wait().unwrap().code(), Some(1));
    assert_eq!(sessions()[3]["unread"], 1);
    fake.rejects(&["message", "4", "late"], "super-code clean 1");
    fake.rejects(&["run", "--resume", "4", "bypass"], "super-code clean 1");
    let next = r#"
        super-code inbox --peek 4 > "$FAKE_STATE/inherited" 2>&1
        super-code run --resume 4 --fresh "Finish the review" > "$FAKE_STATE/resumed" 2>&1"#;
    act(&fake, next, "true");
    fake.stdout_of(&["clean", "1"]);
    assert_has(&fake.read_state("inherited"), &["Check the import path."]);
    assert_has(&fake.read_state("resumed"), &[r#""resumed_from":4"#]);
    assert_eq!(sessions()[3]["unread"], 1);
    assert_eq!(sessions()[5]["parent"], 5);
}
