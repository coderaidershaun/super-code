//! Provides the tests of a job's packets from `packets new` to `packets start` — the
//! folders, every rule a packet must keep, the screen and its hash, the pattern the
//! answers lead to, the person's confirmation and a start that failed — to support a
//! build that starts only on what was shown so that no agent starts on a packet a
//! reader could not check or a person did not see.

use std::fs;

use crate::support::job::{CONFIG, VALIDATION, commit_base, edit_table, hash_of, project, written};
use crate::support::{Fake, stderr_of};

/// A validation that breaks every rule of a packet that one file can break.
const BROKEN: &str = "\
version: 2
good: ''
must:
  - id: X1
    check: Add a test
    run: 'true'
    timeout_s: 0
  - id: M2
    check: The code is clean.
    observe: it looks fine
    expect: { exit: 0 }
    waive_only_if: never
  - id: M2
    check: \"`a` exists.\"
    run: cat validation.yaml
    observe: \"`a`\"
  - id: M4
    check: \"`b` exists.\"
";

/// A validation whose musts are too many and none of them a command, and whose
/// negotiables are too many.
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
fn a_job_is_made_ready_only_when_every_packet_keeps_the_rules_and_its_screen_is_stable() {
    // `packets new` needs the list of orchestrators.
    let fake = project();
    fs::remove_file(fake.project_file(".super-code/jobs/1/orchestrators.txt")).expect("remove");
    let no_list = fake.refused(&["packets", "new", "1"], 1);
    assert!(
        no_list.contains("run `super-code orchestrators --brief-file"),
        "new with no list: {no_list}"
    );

    // It makes one folder per orchestrator, once, and prints how to write them.
    let fake = project();
    let printed = fake.stdout_of(&["packets", "new", "1"]);
    assert!(
        printed.starts_with("Write one packet for each orchestrator")
            && printed.contains("Then run `super-code packets ready 1`.")
            && printed.contains("o1  \"Hello file\"  ")
            && printed.contains("o2  \"Notes\"  "),
        "new prints the authoring text:\n{printed}"
    );
    let o1 = fake.project_file(".super-code/jobs/1/o1");
    assert_eq!(
        fs::read_to_string(o1.join("job.md")).expect("job"),
        "",
        "new: an empty job"
    );
    assert!(
        fs::read_to_string(o1.join("validation.yaml"))
            .expect("skeleton")
            .contains("# must: 1 to 12 checks"),
        "new: a validation skeleton"
    );
    let again = fake.refused(&["packets", "new", "1"], 1);
    assert!(
        again.contains("its packets exist already"),
        "new twice: {again}"
    );

    // `packets ready` of the skeleton lists every fault.
    let output = fake
        .super_code(&["packets", "ready", "1"])
        .output()
        .expect("ready");
    let faults = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.code() == Some(1)
            && faults.contains("o1/job.md: it is empty")
            && faults.contains("o2/validation.yaml: good must be 1 to 3 sentences")
            && faults.contains("o1/validation.yaml: there must be 1 to 12 musts; there are 0")
            && stderr_of(&output).contains("\nerror: 6 fault(s) in the packets of job 1"),
        "ready of the skeleton:\n{faults}{}",
        stderr_of(&output)
    );

    // Each rule of a validation file is a fault of its own.
    for (packet, text) in [("o1", BROKEN.to_owned()), ("o2", too_many())] {
        let dir = fake.project_file(&format!(".super-code/jobs/1/{packet}"));
        fs::write(dir.join("job.md"), "Write out.txt.\n").expect("job");
        fs::write(dir.join("validation.yaml"), text).expect("validation");
    }
    let output = fake
        .super_code(&["packets", "ready", "1"])
        .output()
        .expect("ready");
    let faults = String::from_utf8_lossy(&output.stdout).into_owned();
    for fault in [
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
        "M4: a check has exactly one of `run` and `observe`",
        "o2/validation.yaml: good must be 1 to 3 sentences of at most 80 words; it has 81 words",
        "there must be 1 to 12 musts; there are 13",
        "there may be at most 8 negotiables; there are 10",
        "at least one must needs `run`",
        "N10: observe has more than 40 words",
        "N10: check uses `nice`",
    ] {
        assert!(
            faults.contains(fault),
            "ready names the fault `{fault}`:\n{faults}"
        );
    }
    let validation_file = BROKEN.replace(
        "run: cat validation.yaml\n    observe: \"`a`\"",
        "run: cat validation.yaml",
    );
    fs::write(
        fake.project_file(".super-code/jobs/1/o1/validation.yaml"),
        validation_file,
    )
    .expect("validation");
    let faults = String::from_utf8_lossy(
        &fake
            .super_code(&["packets", "ready", "1"])
            .output()
            .expect("ready")
            .stdout,
    )
    .into_owned();
    assert!(
        faults.contains("M2: run must check the work, not the validation file"),
        "ready names a check of the validation file:\n{faults}"
    );

    // A tier whose skills cannot be had: refused before anything starts, with no halt.
    let fake = written(VALIDATION);
    let strong = "tier-strong: { vendor: claude, model: opus, effort: high";
    fake.write_config(
        "default",
        &CONFIG.replace(strong, &format!("{strong}, skills: [code-tdd]")),
    );
    let refused = fake.refused(&["packets", "ready", "1"], 1);
    assert!(
        refused.contains(
            "job 1: nothing was started: the skills code-tdd need `super-skills`, which is not \
             on PATH"
        ) && refused.contains("then run `super-code packets ready 1` again")
            && fake.stdout_of(&["halt", "show"]).is_empty(),
        "ready without a tier's skills: {refused}"
    );
    fake.write_config("default", CONFIG);

    // A job that keeps the rules: the screen, the setup and a hash that holds.
    let screen = fake.stdout_of(&["packets", "ready", "1"]);
    assert!(
        screen.starts_with(
            "Job 1: 2 orchestrator(s).\nOrchestrators: claude/sonnet/high, and the clean-up \
             claude/sonnet/high, by .super-code/policy.md (sha "
        ) && screen.contains(
            "Tiers they start agents on: small claude/haiku/low, standard claude/sonnet/medium, \
             strong claude/opus/high, frontier claude/fable/high, challenger claude/fable/high.\n\
             o1 \"Hello file\"\n"
        ) && screen
            .contains("   M1 `out.txt` holds the word hello.\n      run: grep -q hello out.txt\n")
            && screen.contains("   + 1 negotiable (super-code packets show 1 --all)"),
        "the screen of a ready job:\n{screen}"
    );
    assert_eq!(
        fs::read_to_string(fake.project_file(".super-code/jobs/1/o1/fitted.md")).expect("fitted"),
        "Write out.txt with the word hello.\n",
        "the job is fitted to its orchestrator"
    );
    let calls = fake.calls();
    let again = fake.stdout_of(&["packets", "ready", "1"]);
    assert_eq!(
        (fake.calls(), &again),
        (calls, &screen),
        "an unchanged packet is not asked again"
    );

    // New models, or an edited policy, give a new screen and hash, without asking again.
    fake.write_config(
        "default",
        &CONFIG.replace(
            "tier-strong: { vendor: claude, model: opus",
            "tier-strong: { vendor: claude, model: sonnet",
        ),
    );
    let after = fake.stdout_of(&["packets", "ready", "1"]);
    fs::write(
        fake.project_file(".super-code/policy.md"),
        "Use one agent.\n",
    )
    .expect("policy");
    let edited = fake.stdout_of(&["packets", "ready", "1"]);
    assert!(
        after.contains("strong claude/sonnet/high"),
        "the new model is shown:\n{after}"
    );
    assert!(
        hash_of(&screen) != hash_of(&after) && hash_of(&after) != hash_of(&edited),
        "new models and a new policy give a new hash"
    );
    assert_eq!(fake.calls(), calls, "system-1 is not asked again");
}

/// The project made ready in a repository with one commit, and the screen's hash.
fn ready_in_git(fake: &Fake) -> String {
    let hash = hash_of(&fake.stdout_of(&["packets", "ready", "1"]));
    commit_base(fake);
    hash
}

#[test]
fn a_build_starts_only_on_the_files_and_models_shown_and_a_person_confirms_only_by_building() {
    // Asked of the person, only the build option confirms, and only for the hash shown.
    let fake = written(VALIDATION);
    edit_table(&fake, &[("confirm: none", "confirm: person")]);
    let hash = hash_of(&fake.stdout_of(&["packets", "ready", "1"]));
    let confirm = |hash: &str, said: &str| {
        let args = ["packets", "confirm", "1", "--hash", hash, "--said", said];
        fake.super_code(&args).output().expect("run confirm")
    };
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
        let refused = confirm(&hash, said);
        assert!(
            refused.status.code() == Some(1) && stderr_of(&refused).contains(reason),
            "confirm said `{said}`: {}",
            stderr_of(&refused)
        );
    }
    let unconfirmed = fake.refused(&["packets", "start", "1"], 1);
    assert!(
        unconfirmed.contains("it is not confirmed"),
        "start before confirm: {unconfirmed}"
    );
    let validation = fake.project_file(".super-code/jobs/1/o2/validation.yaml");
    fs::write(&validation, VALIDATION.replace("hello", "hullo")).expect("edit");
    let changed = confirm(&hash, "Build it");
    assert!(
        stderr_of(&changed).contains("changed since that screen"),
        "confirm of files that changed: {}",
        stderr_of(&changed)
    );
    let hash = hash_of(&fake.stdout_of(&["packets", "ready", "1"]));
    let confirmed = confirm(&hash, "Build it (Recommended)");
    assert!(
        String::from_utf8_lossy(&confirmed.stdout).starts_with("confirmed job=1 hash="),
        "confirm of the build: {}",
        stderr_of(&confirmed)
    );

    // A folder without git is refused at the start.
    let no_git = fake.refused(&["packets", "start", "1"], 1);
    assert!(
        no_git.contains("is not a git repository; a job needs git"),
        "start without git: {no_git}"
    );

    // With no approval asked, start refuses what changed since `ready`.
    let fake = written(VALIDATION);
    let hash = ready_in_git(&fake);
    let job = fake.project_file(".super-code/jobs/1/o1/job.md");
    fs::write(&job, "Write out.txt with the word hullo.\n").expect("edit");
    let changed = fake.refused(&["packets", "start", "1"], 1);
    assert!(
        changed.contains(
            "changed since `packets ready` showed them; run `super-code packets ready 1` again"
        ),
        "start after the job changed: {changed}"
    );
    fs::write(&job, "Write out.txt with the word hello.\n").expect("undo");
    fake.write_config(
        "default",
        &CONFIG.replace(
            "tier-strong: { vendor: claude, model: opus",
            "tier-strong: { vendor: claude, model: sonnet",
        ),
    );
    let models = fake.refused(&["packets", "start", "1"], 1);
    assert!(
        models.contains("the models or the policy changed since `packets ready` showed them"),
        "start after the models changed: {models}"
    );

    // A start that failed half way runs again once its cause is gone.
    fake.stdout_of(&["packets", "ready", "1"]);
    fs::remove_file(fake.path("bin/claude")).expect("the vendor is not installed");
    let failed = fake.refused(&["packets", "start", "1"], 1);
    assert!(
        failed.contains("the orchestrator of o1 did not start"),
        "a failed start: {failed}"
    );
    fake.install("claude");
    fake.set("sleep", "900");
    // The next start fails at o2, and the one after starts o2 only.
    let log = fake.project_file(".super-code/jobs/1/o2/run.jsonl");
    fs::create_dir(&log).expect("o2 cannot write its log");
    let failed = fake.refused(&["packets", "start", "1"], 1);
    assert!(
        failed.contains("o2/run.jsonl"),
        "a start failed at o2: {failed}"
    );
    fs::remove_dir(&log).expect("the cause is gone");
    let started = fake.stdout_of(&["packets", "start", "1"]);
    let lines: Vec<&str> = started.lines().collect();
    assert!(
        lines.len() == 2 && lines[0].starts_with("{\"packet\":\"o1\",\"run\":"),
        "the start run again: {started}"
    );
    let running = fake.stdout_of(&["watch", "--once"]);
    assert_eq!(
        running.matches("purpose=code-orchestration ").count(),
        2,
        "o1 is not started a second time: {running}"
    );
    assert_eq!(
        fake.stdout_of(&["halt", "show"]),
        "",
        "a failed start raises no halt"
    );

    // Once started, the job is not made ready, confirmed or started again.
    for (args, said) in [
        (vec!["packets", "start", "1"], "it has started already"),
        (vec!["packets", "ready", "1"], "it has started"),
        (
            vec![
                "packets", "confirm", "1", "--hash", &hash, "--said", "Build it",
            ],
            "it has started",
        ),
    ] {
        let refused = fake.refused(&args, 1);
        assert!(refused.contains(said), "{args:?} once started: {refused}");
    }
    assert!(
        fake.stdout_of(&["packets", "show", "1"])
            .contains("o1 status=running\n"),
        "the job runs"
    );
    fake.stdout_of(&["packets", "stop", "1"]);

    // A label that starts with a dash and worktrees under a path with a space start as any other.
    let fake = project();
    let folder = fake.project_file(".super-code/jobs/1");
    fs::write(folder.join("orchestrators.txt"), "label=\"-v flag\"\n").expect("list");
    fake.stdout_of(&["packets", "new", "1"]);
    fs::write(
        folder.join("o1/job.md"),
        "Write out.txt with the word hello.\n",
    )
    .expect("job");
    fs::write(folder.join("o1/validation.yaml"), VALIDATION).expect("validation");
    ready_in_git(&fake);
    let output = fake
        .super_code(&["packets", "start", "1"])
        .env("SUPER_CODE_TREES", fake.path("my trees"))
        .output()
        .expect("start");
    assert!(
        String::from_utf8_lossy(&output.stdout).starts_with("{\"packet\":\"o1\",\"run\":"),
        "a dash label starts: {}",
        stderr_of(&output)
    );
    let prompt = fs::read_to_string(folder.join("o1/prompt.md")).expect("prompt");
    assert!(
        prompt.contains("- Your worktree: ")
            && prompt.contains("/my trees/1/o1. All work happens in it."),
        "the worktree in the folder named:\n{prompt}"
    );
    fake.wait_for_runs_to_end();
}
