//! Provides scenarios for packet validation and confirmation, to support reviewed builds
//! so that only the exact files and models shown can start.

use std::fs;

use crate::support::job::{
    CONFIG, JOB_TEXT, VALIDATION, commit_base, edit_table, hash_of, project, written,
};
use crate::support::{Fake, assert_has, rejected, stderr_of, stdout};

const START: &[&str] = &["packets", "start", "1"];
const READY: &[&str] = &["packets", "ready", "1"];
const STRONG: &str = "tier-strong: { vendor: claude, model: opus, effort: high";

const BROKEN: &str = r#"version: 2
good: ''
must:
  - { id: X1, check: Add a test, run: 'true', timeout_s: 0 }
  - { id: M2, check: The code is clean., observe: it looks fine, expect: { exit: 0 }, waive_only_if: never }
  - { id: M2, check: "`a` exists.", run: cat a, observe: "`a`" }
  - { id: M3, check: "`a` exists.", run: cat validation.yaml }
  - { id: M4, check: "`b` exists." }
  - { id: M5, check: "Only b changed.", run: 'git status --porcelain | grep -q b' }
"#;

fn too_many() -> String {
    let observe =
        |id: String| format!("  - {{ id: {id}, check: \"`x` holds it.\", observe: \"`x`\" }}\n");
    let musts: String = (1..=13).map(|n| observe(format!("M{n}"))).collect();
    let negotiables: String = (1..=9).map(|n| observe(format!("N{n}"))).collect();
    let long = "word ".repeat(41);
    format!(
        "version: 1\ngood: {}\nmust:\n{musts}negotiable:\n{negotiables}  - {{ id: N10, check: \"`x` is nice.\", observe: \"`x` {long}\" }}\n",
        "word ".repeat(81)
    )
}

#[test]
fn new_requires_orchestrators_and_writes_the_skeleton_once() {
    let fake = crate::support::job::project_with_defaults();
    let labels = fake.read_job("orchestrators.txt");
    fs::remove_file(fake.job_file("orchestrators.txt")).unwrap();
    let new = &["packets", "new", "1"];
    fake.rejects(new, "run `super-code orchestrators --brief-file");
    fake.write_job("orchestrators.txt", &labels);
    let printed = fake.packets("new");
    assert!(printed.starts_with("Write one packet for each orchestrator"));
    assert_has(
        &printed,
        &[
            "Then run `super-code packets ready 1`.",
            "o1  \"Hello file\"  ",
            "o2  \"Notes\"  ",
        ],
    );
    for id in ["o1", "o2"] {
        assert_eq!(fake.read_job(&format!("{id}/job.md")), "");
        let template = fake.read_job(&format!("{id}/validation.yaml"));
        assert_has(&template, &["# must: 1 to 12 checks"]);
    }
    fake.rejects(new, "its packets exist already");
    let result = fake.super_code(READY).assert().code(1);
    let out = result.get_output();
    assert_has(
        &String::from_utf8_lossy(&out.stdout),
        &[
            "o1/job.md: it is empty",
            "o2/validation.yaml: good must be 1 to 3 sentences",
            "o1/validation.yaml: there must be 1 to 12 musts; there are 0",
        ],
    );
    let errors = stderr_of(out);
    assert_has(&errors, &["\nerror: 6 fault(s) in the packets of job 1"]);
}

#[test]
fn an_interrupted_packet_list_is_completed_without_overwriting_authored_work() {
    let fake = written(VALIDATION);
    let files = [
        fake.read_job("o1/job.md"),
        fake.read_job("o2/validation.yaml"),
    ];
    fake.query::<String>("DELETE FROM packet WHERE id = 'o2'");
    fake.rejects(READY, "packets new 1");
    fake.write_job("orchestrators.txt", "label=Replacement\nlabel=Notes\n");
    fake.rejects(&["packets", "new", "1"], "changed");
    fake.write_job("orchestrators.txt", "label=\"Hello file\"\nlabel=Notes\n");
    fake.packets("new");
    assert_eq!(
        files,
        [
            fake.read_job("o1/job.md"),
            fake.read_job("o2/validation.yaml")
        ]
    );
    assert!(fake.packets("ready").contains("2 orchestrator(s)"));
}

#[test]
fn ready_distinguishes_a_dirty_file_assertion_from_diagnostics() {
    let dependent = VALIDATION.replace(
        "grep -q hello out.txt",
        r#"test "$(git status --porcelain | sort)" = "?? out.txt""#,
    );
    let fake = written(&dependent);
    let bad = fake.super_code(READY).assert().code(1);
    assert!(
        String::from_utf8_lossy(&bad.get_output().stdout)
            .contains("git status changes after commit")
    );
    let diagnostic = VALIDATION.replace(
        "grep -q hello out.txt",
        "git status --short && grep -q hello out.txt",
    );
    let quoted = VALIDATION.replace(
        "grep -q hello out.txt",
        "grep -q 'git status --porcelain' README.md",
    );
    fake.write_packet("o1", &diagnostic);
    fake.write_packet("o2", &quoted);
    assert!(fake.packets("ready").contains("2 orchestrator(s)"));
}

#[test]
fn ready_reports_all_faults_across_packets() {
    let fake = written(BROKEN);
    fake.write_packet("o2", &too_many());
    let result = fake.super_code(READY).assert().code(1);
    let faults = String::from_utf8_lossy(&result.get_output().stdout);
    assert_has(
        &faults,
        &[
            "o1/validation.yaml: version must be 1",
            "good must be 1 to 3 sentences of at most 80 words; it has 0 words",
            "X1: a must id is M1, M2 and so on",
            "X1: check must be one sentence on one line, at most 30 words, ending in a full stop",
            "X1: check begins with `add`, a step; write the end state",
            "X1: run cannot fail, so it proves nothing",
            "X1: timeout_s is 1 to 3600",
            "M2: `expect` and `timeout_s` go only with `run`",
            "M2: observe names no place to look",
            "M2: check uses `clean`, a judgement no reader can confirm",
            "M2: a must cannot be waived",
            "M2: the id is used twice",
            "M2: a check has exactly one of `run` and `observe`",
            "M3: run must check the work, not the validation file",
            "M4: a check has exactly one of `run` and `observe`",
            "M5: git status changes after commit",
            "o2/validation.yaml: good must be 1 to 3 sentences of at most 80 words; it has 81 words",
            "there must be 1 to 12 musts; there are 13",
            "there may be at most 8 negotiables; there are 10",
            "at least one must needs `run`",
            "N10: observe has more than 40 words",
            "N10: check uses `nice`",
        ],
    );
}

fn change_model(fake: &Fake) {
    let replacement = STRONG.replace("opus", "sonnet");
    fake.write_config("default", &CONFIG.replace(STRONG, &replacement));
}

#[test]
fn readiness_checks_skills_and_binds_the_hash_to_models_and_policy_without_refitting() {
    let fake = written(VALIDATION);
    let skills = format!("{STRONG}, skills: [test-tdd]");
    fake.write_config("default", &CONFIG.replace(STRONG, &skills));
    assert_has(
        &fake.refused(READY, 1),
        &[
            "job 1: nothing was started: the skills test-tdd need `super-skills`, which is not on PATH",
            "then run `super-code packets ready 1` again",
        ],
    );
    assert_eq!(fake.stdout_of(&["halt", "show"]), "");
    fake.write_config("default", CONFIG);
    let screen = fake.packets("ready");
    assert!(screen.starts_with(
        "Job 1: 2 orchestrator(s).\nOrchestrators: claude/sonnet/high, and the clean-up \
        claude/sonnet/high, by .super-code/policy.md (sha "
    ));
    assert_has(
        &screen,
        &[
            "Tiers they start agents on: small claude/haiku/low, standard claude/sonnet/medium, \
         strong claude/opus/high, frontier claude/fable/high, challenger claude/fable/high.\n\
         o1 \"Hello file\"\n",
            "   M1 `out.txt` holds the word hello.\n      run: grep -q hello out.txt\n",
            "   + 1 negotiable (super-code packets show 1 --all)",
        ],
    );
    assert_eq!(fake.read_job("o1/fitted.md"), JOB_TEXT);
    let calls = fake.calls();
    assert_eq!(fake.packets("ready"), screen);
    change_model(&fake);
    let after = fake.packets("ready");
    assert_has(&after, &["strong claude/sonnet/high"]);
    assert_ne!(hash_of(&screen), hash_of(&after));
    fake.write(".super-code/policy.md", "Use one agent.\n");
    assert_ne!(hash_of(&after), hash_of(&fake.packets("ready")));
    assert_eq!(fake.calls(), calls);
}

fn confirm(fake: &Fake, hash: &str, said: &str) -> assert_cmd::Command {
    fake.super_code(&["packets", "confirm", "1", "--hash", hash, "--said", said])
}

#[test]
fn only_build_it_confirms_the_unchanged_packet() {
    let fake = written(VALIDATION);
    edit_table(&fake, &[("confirm: none", "confirm: person")]);
    let hash = hash_of(&fake.packets("ready"));
    for (said, reason) in [
        ("Stop", "the person chose to stop: start nothing"),
        (
            "Check the models first",
            "wait until they have edited the config file",
        ),
        ("Change something", "ask what, change the packets"),
        (
            "yes, go ahead",
            "only \"Build it\" confirms; ask the person with the choice",
        ),
    ] {
        rejected(confirm(&fake, &hash, said), reason);
    }
    fake.rejects(START, "it is not confirmed");
    fake.write_packet("o2", &VALIDATION.replace("hello", "hullo"));
    rejected(
        confirm(&fake, &hash, "Build it"),
        "changed since that screen",
    );
    let hash = hash_of(&fake.packets("ready"));
    let result = stdout(confirm(&fake, &hash, "Build it (Recommended)"));
    assert!(result.starts_with("confirmed job=1 hash="));
    fake.start_job();
    assert!(fake.project_file(".git").is_dir());
}

#[test]
fn start_rejects_drift_and_retries_only_the_orchestrator_that_failed() {
    let fake = written(VALIDATION);
    let hash = hash_of(&fake.packets("ready"));
    commit_base(&fake);
    fake.write_job("o1/job.md", &JOB_TEXT.replace("hello", "hullo"));
    fake.rejects(
        START,
        "changed since `packets ready` showed them; run `super-code packets ready 1` again",
    );
    fake.write_job("o1/job.md", JOB_TEXT);
    change_model(&fake);
    fake.rejects(
        START,
        "the models or the policy changed since `packets ready` showed them",
    );
    fake.packets("ready");
    fs::remove_file(fake.path("bin/claude")).unwrap();
    fake.rejects(START, "the orchestrator of o1 did not start");
    fake.install("claude");
    fake.set("sleep", "900");
    let log = fake.job_file("o2/run.jsonl");
    fs::create_dir(&log).unwrap();
    fake.rejects(START, "o2/run.jsonl");
    fs::remove_dir(log).unwrap();
    let started = fake.packets("start");
    assert!(started.starts_with("{\"packet\":\"o1\",\"run\":"));
    assert_eq!(started.lines().count(), 2);
    let running = fake.stdout_of(&["watch", "--once"]);
    let runs = running.matches("purpose=code-orchestration ").count();
    assert_eq!(runs, 2, "{running}");
    assert_eq!(fake.stdout_of(&["halt", "show"]), "");
    fake.rejects(START, "it has started already");
    fake.rejects(READY, "it has started");
    rejected(confirm(&fake, &hash, "Build it"), "it has started");
    assert_has(&fake.packets("show"), &["o1 status=running\n"]);
    fake.packets("stop");
    fake.wait_for_runs_to_end();
}

#[test]
fn start_preserves_a_leading_dash_and_spaces_in_the_worktree_path() {
    let fake = project();
    fake.write_job("orchestrators.txt", "label=\"-v flag\"\n");
    fake.packets("new");
    fake.write_packet("o1", VALIDATION);
    fake.packets("ready");
    commit_base(&fake);
    let mut start = fake.super_code(START);
    start.env("SUPER_CODE_TREES", fake.path("my trees"));
    assert!(stdout(start).starts_with("{\"packet\":\"o1\",\"run\":"));
    let prompt = fake.read_job("o1/prompt.md");
    let tree = "/my trees/1/o1. All work happens in it.";
    assert_has(&prompt, &["- Your worktree: ", tree]);
    fake.wait_for_runs_to_end();
}
