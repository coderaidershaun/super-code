//! Provides the tests of a job's worktrees — each orchestrator started detached in
//! its own copy of the person's tree, writers in worktrees of their own, the merge,
//! `verify`, and the edges of each — to support jobs in real repositories
//! so that no step loses the person's work or takes a file that is not the job's.

use std::fs;
use std::path::PathBuf;

use crate::support::job::{
    VALIDATION, as_orchestrator, commit_base, edit_table, finish, git, packets_of, ready, started,
};
use crate::support::{Fake, stderr_of, wait_until};

/// A `tier-standard` writer in `tree`, started by packet o1's orchestrator `run`
/// and running until the test ends it.
fn writer(fake: &Fake, run: i64, tree: &std::path::Path) -> std::process::Child {
    fake.set("sleep", "900");
    let packet = fake.project_file(".super-code/jobs/1/o1");
    let child = fake.spawn_with(
        &[
            "run",
            "--purpose",
            "tier-standard",
            "--cwd",
            tree.to_str().expect("utf8"),
            "work",
        ],
        &[
            ("SUPER_CODE_PACKET", packet.to_str().expect("utf8")),
            ("SUPER_CODE_RUN", &run.to_string()),
        ],
    );
    wait_until("the writer runs", || {
        fake.stdout_of(&["watch", "--once"])
            .contains("purpose=tier-standard")
    });
    child
}

#[test]
fn each_orchestrator_starts_detached_in_its_own_copy_and_stop_ends_them() {
    let (fake, packets) = started(VALIDATION, &[]);

    // Each worktree is a copy of the person's tree, made without touching it.
    let (_, o1) = &packets[0];
    assert!(
        o1.ends_with("work-super-code/1/o1"),
        "o1's worktree: {}",
        o1.display()
    );
    assert_eq!(
        fs::read_to_string(o1.join("draft.txt")).expect("draft"),
        "draft\n",
        "an uncommitted file is copied"
    );
    assert_eq!(
        git(&fake, &["diff", "--cached", "--name-only"]),
        "",
        "the person's index is untouched"
    );
    assert!(
        git(&fake, &["status", "--porcelain"]).contains("?? draft.txt\n"),
        "the draft stays uncommitted"
    );
    assert!(
        !o1.join(".super-code/jobs").exists(),
        "the job folders stay out of the base"
    );
    let branches = git(&fake, &["branch", "--list", "super-code/*"]);
    assert!(
        branches.contains("super-code/1/o1") && branches.contains("super-code/1/o2"),
        "a branch for each packet: {branches}"
    );

    // Each orchestrator is detached, has its packet, and no sub-agent tool.
    let waited = fake.stdout_of(&["packets", "wait", "1", "--timeout", "300"]);
    assert!(
        waited.contains("o1 status=unfinished run="),
        "the orchestrators ended unfinished: {waited}"
    );
    let (mut switch, mut text) = (false, false);
    for call in 1..=fake.calls() {
        let (args, stdin) = fake.call(call);
        switch |= args
            .windows(2)
            .any(|pair| pair == ["--disallowedTools", "Agent,Task"]);
        text |= stdin.contains("Write out.txt with the word hello.\n\n## How this job runs\n");
    }
    assert!(
        switch && text,
        "an orchestrator gets its packet and no sub-agent tool"
    );
    let environment = fake.environment();
    let binary = assert_cmd::cargo::cargo_bin("super-code");
    let folder = binary.parent().expect("a folder").display().to_string();
    assert!(
        environment.contains(&format!("PATH={folder}:"))
            && environment.contains("SUPER_CODE_BASE="),
        "super-code is first on the orchestrator's PATH, with the base named"
    );
    let prompt =
        fs::read_to_string(fake.project_file(".super-code/jobs/1/o1/prompt.md")).expect("prompt");
    assert!(
        prompt.contains("super-code check pattern")
            && prompt.contains("\n# The policy\n\n# super-code policy\n"),
        "the prompt says to record the pattern, and holds the policy:\n{prompt}"
    );

    // An orchestrator that ended before `check done` is started once more, in its
    // worktree with its work so far, and never a third time.
    assert!(
        waited.contains("Not finished: o1, o2.")
            && waited.contains("Run `super-code packets start 1` to start each once more"),
        "wait says what to do: {waited}"
    );
    let again = packets_of(&fake.stdout_of(&["packets", "start", "1"]));
    assert!(
        again[0].1 == *o1 && again[0].0 != packets[0].0,
        "o1 has a new orchestrator in its worktree: {again:?}"
    );
    let waited = fake.stdout_of(&["packets", "wait", "1", "--timeout", "300"]);
    let prompt =
        fs::read_to_string(fake.project_file(".super-code/jobs/1/o1/prompt.md")).expect("prompt");
    assert!(
        prompt.contains("An earlier orchestrator of this job ended before"),
        "the second orchestrator is told of the first:\n{prompt}"
    );
    let third = fake.refused(&["packets", "start", "1"], 1);
    assert!(
        waited.contains("That has happened 2 times, so it is not started again")
            && waited.contains("Tell the person.")
            && third.contains("o1 has had 2 orchestrators and neither finished"),
        "the second time goes to the person: {waited}{third}"
    );
    fake.stdout_of(&["packets", "merge", "1"]);
    let output = fake.super_code(&["packets", "verify", "1"]).output();
    let unverified = String::from_utf8_lossy(&output.expect("verify").stdout).into_owned();
    assert!(
        unverified.starts_with(
            "An orchestrator did not finish its job: o1 (unfinished), o2 (unfinished). \
             Nothing is committed. The work is kept: the merged tree "
        ),
        "verify of an unfinished job: {unverified}"
    );

    // Only an orchestrator has the sub-agent tool turned off.
    fake.stdout_of(&["run", "--purpose", "tier-standard", "x"]);
    let worker = fake.args().expect("the worker ran");
    assert!(
        !worker
            .windows(2)
            .any(|pair| pair == ["--disallowedTools", "Agent,Task"]),
        "a worker: {worker:?}"
    );

    // Only a running orchestrator records its pattern, and watch shows it;
    // `packets stop` ends running orchestrators within seconds.
    let fake = ready(VALIDATION);
    commit_base(&fake);
    fake.set("sleep", "900");
    let started = packets_of(&fake.stdout_of(&["packets", "start", "1"]));
    let orchestrator = started[0].0.to_string();
    let by_other = fake
        .super_code(&["check", "pattern", "freehand", "--reason", "one part"])
        .env(
            "SUPER_CODE_PACKET",
            fake.project_file(".super-code/jobs/1/o1"),
        )
        .output()
        .expect("check pattern");
    assert!(
        stderr_of(&by_other).contains("only the orchestrator"),
        "a pattern recorded by another: {}",
        stderr_of(&by_other)
    );
    let recorded = as_orchestrator(
        &fake,
        "o1",
        started[0].0,
        &[
            "check",
            "pattern",
            "fan-out",
            "--add",
            "critic",
            "--reason",
            "two parts",
        ],
    )
    .output()
    .expect("check pattern");
    assert_eq!(
        String::from_utf8_lossy(&recorded.stdout),
        "pattern fan-out+critic recorded\n",
        "the orchestrator records its pattern"
    );
    let watched = fake.stdout_of(&["watch", "--once"]);
    assert!(
        watched.contains(&format!("run={orchestrator} "))
            && watched.contains("pattern=fan-out adds=critic"),
        "watch shows the pattern:\n{watched}"
    );
    assert_eq!(
        fake.stdout_of(&["packets", "stop", "1"]),
        "stopped job=1 packets=o1,o2\n",
        "stop"
    );
    let waited = fake.stdout_of(&["packets", "wait", "1", "--timeout", "120"]);
    assert!(
        waited.contains("Request 1 stopped by the person."),
        "wait after stop: {waited}"
    );
    fake.wait_for_runs_to_end();
}

#[test]
fn a_writer_gets_its_own_worktree_and_a_run_that_outlives_done_holds_the_merge() {
    let (fake, packets) = started(VALIDATION, &[]);
    let (run, tree) = &packets[0];

    // A parallel writer gets its own worktree and merges back.
    let new = as_orchestrator(&fake, "o1", *run, &["tree", "new", "--label", "docs"])
        .output()
        .expect("tree new");
    let path = PathBuf::from(String::from_utf8_lossy(&new.stdout).trim());
    assert!(
        path.ends_with("work-super-code/1/o1-w1"),
        "the writer's worktree: {}",
        path.display()
    );
    fs::write(path.join("notes.md"), "out.txt\n").expect("work");
    let merged = as_orchestrator(
        &fake,
        "o1",
        *run,
        &["tree", "merge", path.to_str().expect("utf8")],
    )
    .output()
    .expect("tree merge");
    assert_eq!(
        String::from_utf8_lossy(&merged.stdout),
        "merged super-code/1/o1-w1\n",
        "tree merge"
    );
    assert_eq!(
        fs::read_to_string(tree.join("notes.md")).expect("merged"),
        "out.txt\n",
        "the work merged back"
    );

    // Two worktrees asked for at once are both made.
    let ask = || {
        as_orchestrator(&fake, "o1", *run, &["tree", "new"])
            .output()
            .expect("tree new runs")
    };
    let (first, second) = std::thread::scope(|scope| {
        let first = scope.spawn(ask);
        let second = scope.spawn(ask);
        (first.join().expect("first"), second.join().expect("second"))
    });
    assert!(
        first.status.success() && second.status.success() && first.stdout != second.stdout,
        "two worktrees at once: {}{}",
        stderr_of(&first),
        stderr_of(&second)
    );
    assert_eq!(
        fake.stdout_of(&["halt", "show"]),
        "",
        "two worktrees at once raise no halt"
    );

    // A second writer in one worktree is refused.
    let mut first = writer(&fake, *run, tree);
    let second = as_orchestrator(
        &fake,
        "o1",
        *run,
        &[
            "run",
            "--purpose",
            "tier-standard",
            "--cwd",
            tree.to_str().expect("utf8"),
            "more",
        ],
    )
    .output()
    .expect("second writer");
    assert!(
        stderr_of(&second).contains("give each parallel writer its own worktree"),
        "a second writer: {}",
        stderr_of(&second)
    );

    // A run that outlives `check done` holds `wait` and `merge`.
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    let waited = fake.refused(&["packets", "wait", "1", "--timeout", "1"], 1);
    assert!(
        waited.contains("still at work after the timeout: o1"),
        "wait for a late run: {waited}"
    );
    let merge = fake.refused(&["packets", "merge", "1"], 1);
    assert!(
        merge.contains("o1 still at work"),
        "merge with a late run: {merge}"
    );
    first.kill().expect("kill");
    first.wait().expect("wait");
}

#[test]
fn merge_and_verify_keep_only_the_jobs_files_off_the_persons_branch_until_the_end() {
    // Merge, verify with `apply: none`, then apply and remove by hand.
    let (fake, packets) = started(VALIDATION, &[]);
    fs::create_dir_all(packets[0].1.join("__pycache__")).expect("cache folder");
    fs::write(packets[0].1.join("__pycache__/out.cpython-314.pyc"), "x").expect("cache");
    fs::create_dir_all(packets[0].1.join("calc.egg-info")).expect("build folder");
    fs::write(packets[0].1.join("calc.egg-info/PKG-INFO"), "x").expect("build output");
    fs::write(packets[0].1.join("a-cache-1.tmp"), "x")
        .expect("a file a pattern of the table names");
    fs::write(packets[0].1.join("b-cache.tmp"), "x").expect("a file no pattern names");
    fs::write(packets[0].1.join("café notes.txt"), "hello\n").expect("a name that is not ASCII");
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    edit_table(
        &fake,
        &[
            ("never: [", "never: [\"*-cache-*.tmp\", "),
            ("apply: commit", "apply: none"),
        ],
    );
    let merged = fake.stdout_of(&["packets", "merge", "1"]);
    assert!(
        merged.starts_with("merged job=1 tree=")
            && merged.contains("packets=o1,o2\n")
            && merged.contains("left_out packet=o1 file=__pycache__/out.cpython-314.pyc\n")
            && merged.contains("left_out packet=o1 file=calc.egg-info/PKG-INFO\n")
            && merged.contains("left_out packet=o1 file=a-cache-1.tmp\n"),
        "merge leaves cache and build output out:\n{merged}"
    );
    let report = fake.stdout_of(&["packets", "verify", "1"]);
    for said in [
        "o1 \"Hello file\": done_with_shortfalls. Pattern not recorded; workers: none.",
        "   M1 pass  run by super-code on the merged tree\n   N1 not met: no notes file\n",
        "Outside super-code: none seen.\nCommitted: ",
        " on super-code/1/merged.\nNew files: b-cache.tmp, café notes.txt, out.txt.\n",
        "New files left out: __pycache__/out.cpython-314.pyc, a-cache-1.tmp, calc.egg-info/PKG-INFO.\n",
        "\n\nClean-up of job 1, from ",
        "Not applied: config-orchestration.yaml says `apply: none`, so the result stays on the branch super-code/1/merged.\n",
    ] {
        assert!(report.contains(said), "verify says `{said}`:\n{report}");
    }
    assert_eq!(
        git(&fake, &["log", "-1", "--format=%B", "super-code/1/merged"]),
        "Write out.txt.\n\nValidated by super-code, job 1: every must passes on the merged tree.\n\n\
         o1 \"Hello file\": 1/1 musts proved by command, 0 by the orchestrator's word.\n  \
         N1 not met: no notes file\n\n\
         o2 \"Notes\": 1/1 musts proved by command, 0 by the orchestrator's word.\n  \
         N1 not met: no notes file\n\nNew files: b-cache.tmp, café notes.txt, out.txt.\n\
         New files left out: __pycache__/out.cpython-314.pyc, a-cache-1.tmp, calc.egg-info/PKG-INFO.\n\n",
        "the validated commit's message"
    );
    assert_eq!(
        git(&fake, &["rev-parse", "super-code/1/merged^"]),
        git(&fake, &["rev-parse", "refs/super-code/1/base"]),
        "one commit holds the whole validated change"
    );
    assert_eq!(
        git(&fake, &["show", "super-code/1/merged:café notes.txt"]),
        "hello\n",
        "a name that is not ASCII"
    );
    assert_eq!(
        git(&fake, &["log", "--format=%s"]),
        "base\n",
        "the person's branch is untouched"
    );
    assert!(
        !fake.project_file("out.txt").exists(),
        "nothing reaches the person's tree"
    );
    let again = fake.refused(&["packets", "merge", "1"], 1);
    assert!(
        again.contains("it is verified and committed already"),
        "merge after verify: {again}"
    );
    // Neither on the person's branch nor pushed: the branch is the only copy.
    let only_copy = fake.refused(&["packets", "remove", "1"], 1);
    assert!(
        only_copy.contains(
            "its result exists only on the branch super-code/1/merged: it was neither committed \
             onto your branch nor pushed, so removing would lose it; `super-code packets remove 1 \
             --force` removes it anyway"
        ),
        "remove of the only copy: {only_copy}"
    );
    let folder = packets[0]
        .1
        .parent()
        .expect("the job's worktrees")
        .to_path_buf();
    fs::write(folder.join(".DS_Store"), "x").expect("a stray file");
    assert_eq!(
        fake.stdout_of(&["packets", "remove", "1", "--force"]),
        "removed job=1 worktrees=3 branches=3\n",
        "remove"
    );
    assert!(
        folder.join(".DS_Store").is_file(),
        "a stray file beside the worktrees is not ours"
    );
    assert_eq!(
        git(&fake, &["branch", "--list", "super-code/*"]),
        "",
        "the branches are removed"
    );
    assert_eq!(
        fake.stdout_of(&["halt", "show"]),
        "",
        "remove raises no halt"
    );

    // A conflict stops the merge until it is resolved, and a broken result fails verify;
    // here out.txt is in the base, so the packets commit no new file.
    let (fake, packets) = started(VALIDATION, &[("out.txt", "start\n")]);
    finish(&fake, "o1", &packets[0], "hello one\n");
    finish(&fake, "o2", &packets[1], "hello two\n");
    let conflict = fake
        .super_code(&["packets", "merge", "1"])
        .output()
        .expect("merge");
    assert!(
        String::from_utf8_lossy(&conflict.stdout) == "out.txt\n"
            && stderr_of(&conflict).contains("merging o2 conflicts in the files above"),
        "a conflict: {}",
        stderr_of(&conflict)
    );
    let merged_tree = packets[0].1.parent().expect("job folder").join("merged");
    let still = fake.refused(&["packets", "merge", "1", "--continue"], 1);
    assert!(
        still.contains("still hold conflict markers"),
        "continue with markers: {still}"
    );
    // The conflict is resolved to something neither orchestrator's must accepts.
    fs::write(merged_tree.join("out.txt"), "nope\n").expect("resolve");
    assert!(
        fake.stdout_of(&["packets", "merge", "1", "--continue"])
            .ends_with("packets=o1,o2\n"),
        "continue"
    );

    // A must that fails only on the merged tree goes to an agent there: two on the
    // strong tier, then two a tier higher, and only then is the person told.
    let failed = fake
        .super_code(&["packets", "verify", "1"])
        .output()
        .expect("verify");
    let report = String::from_utf8_lossy(&failed.stdout);
    assert!(
        failed.status.code() == Some(1)
            && report.starts_with(&format!(
                "A must fails on the merged tree: o1 M1, o2 M1. 4 agent(s) were given it on the \
                 merged tree, and it still fails. Nothing is committed. The work is kept: the \
                 merged tree {} on the branch super-code/1/merged, and each orchestrator's \
                 worktree beside it.\n",
                merged_tree.display()
            ))
            && report
                .contains("M1 FAIL on the merged tree (passed in o1's tree): exit 1 (expected 0)")
            && report.contains(" (tier-strong) was given o1 M1, o2 M1; it ended completed (")
            && report.contains(", cost not reported).\nFix 3 on the merged tree: run ")
            && report.contains(" (tier-frontier) was given o1 M1, o2 M1; it ended completed ("),
        "verify of a result no agent fixed:\n{report}{}",
        stderr_of(&failed)
    );
    let prompt = fs::read_to_string(fake.project_file(".super-code/jobs/1/verify/fix-1.md"))
        .expect("the prompt of the first fix");
    assert!(
        prompt.contains("- o1 M1 `grep -q hello out.txt`:\n    exit 1 (expected 0)\n"),
        "the agent is given the must and what it printed:\n{prompt}"
    );

    // An agent that fixes it: the checks pass, and the job goes on to its commit.
    fake.set("act", "echo 'hello both' > out.txt\n");
    let report = fake.stdout_of(&["packets", "verify", "1"]);
    assert!(
        report.contains("   M1 pass  run by super-code on the merged tree\n")
            && report.contains("\nFix 1 on the merged tree: run ")
            && report.contains("\nCommitted: ")
            && !report.contains("FAIL")
            && git(&fake, &["show", "super-code/1/merged:out.txt"]) == "hello both\n",
        "verify of a result an agent fixed, and the fix in the job's result:\n{report}"
    );
}
