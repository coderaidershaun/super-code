//! Provides worktree scenarios for parallel orchestrators and writers, to support
//! safe merges so that each job keeps only its own verified work.

use std::fs;
use std::path::Path;

use crate::support::job::{
    CONFIG, VALIDATION, as_orchestrator, edit_table, finish, git, packets_of, started,
    started_with_mode,
};
use crate::support::{assert_has, rejected, stderr_of, stdout, wait_until};

const MERGE: &[&str] = &["packets", "merge", "1"];
const VERIFY: &[&str] = &["packets", "verify", "1"];
const START: &[&str] = &["packets", "start", "1"];
const WAIT: &[&str] = &["packets", "wait", "1", "--timeout", "300"];

#[test]
fn packet_contention_yields_to_the_wait_timeout_and_limits_nested_writers() {
    let (fake, packets) = started(VALIDATION, &[]);
    let (owner, tree) = &packets[0];
    let guard = fs::File::open(fake.job_file("o1")).unwrap();
    guard.lock().unwrap();
    let mut wait = fake.super_code(&["packets", "wait", "1", "--timeout", "0"]);
    wait.timeout(std::time::Duration::from_secs(3));
    rejected(wait, "still at work after the timeout");
    // A check inside the final judgement can itself try to start a worker.
    // It cannot wait on the outer command's own packet lock.
    let mut writer = as_orchestrator(
        &fake,
        "o1",
        *owner,
        &[
            "run",
            "--tier",
            "standard",
            "--cwd",
            tree.to_str().unwrap(),
            "write",
        ],
    );
    writer.timeout(std::time::Duration::from_secs(6));
    rejected(writer, "packet o1 is busy");
    drop(guard);
    finish(&fake, "o1", &packets[0], "hello\n");
    assert!(
        fake.stdout_of(WAIT)
            .contains("o1 status=done_with_shortfalls")
    );
}

#[test]
fn detached_orchestrators_get_a_private_copy_and_one_retry_with_the_same_brief() {
    let (fake, packets) = started(VALIDATION, &[]);
    for (id, (_, tree)) in ["o1", "o2"].iter().zip(&packets) {
        let expected = format!("work-super-code/1/{id}");
        assert!(tree.ends_with(expected), "{}", tree.display());
        let draft = fs::read_to_string(tree.join("draft.txt")).unwrap();
        assert_eq!(draft, "draft\n");
        assert!(!tree.join(".super-code/jobs").exists());
    }
    assert_eq!(fake.git("diff --cached --name-only"), "");
    assert_has(&fake.git("status --porcelain"), &["?? draft.txt\n"]);
    assert_has(
        &fake.git("branch --list super-code/*"),
        &["super-code/1/o1", "super-code/1/o2"],
    );

    let waited = fake.stdout_of(WAIT);
    assert_has(
        &waited,
        &[
            "o1 status=unfinished run=",
            "Not finished: o1, o2.",
            "Run `super-code packets start 1` to start each once more",
        ],
    );
    let disallows_agents = |args: &[String]| {
        args.windows(2)
            .any(|pair| pair == ["--disallowedTools", "Agent,Task"])
    };
    let mut calls = (1..=fake.calls()).map(|call| fake.call(call));
    let brief = "Write out.txt with the word hello.\n\n## How this job runs\n";
    assert!(calls.any(|(args, text)| disallows_agents(&args) && text.contains(brief)));
    let bin = assert_cmd::cargo::cargo_bin("super-code");
    let path = format!("PATH={}:", bin.parent().unwrap().display());
    assert_has(&fake.environment(), &[&path, "SUPER_CODE_BASE="]);
    let prompt = || fake.read_job("o1/prompt.md");
    assert_has(
        &prompt(),
        &[
            "super-code check pattern",
            "\n# The policy\n\n# super-code policy\n",
        ],
    );

    fake.write_config("different", CONFIG);
    fake.rejects(
        &["packets", "start", "1", "--config", "different"],
        "restore the reviewed setup",
    );
    let saved = fake.read_job("brief.md");
    fake.write_job("brief.md", "Replace the job.");
    fake.rejects(START, "files changed");
    fake.write_job("brief.md", &saved);
    let again = packets_of(&fake.packets("start"));
    assert_eq!(again[0].1, packets[0].1);
    assert_ne!(again[0].0, packets[0].0);
    let waited = fake.stdout_of(WAIT);
    assert_has(
        &prompt(),
        &["An earlier orchestrator of this job ended before"],
    );
    assert_has(
        &waited,
        &[
            "That has happened 2 times, so it is not started again",
            "Tell the person.",
        ],
    );
    fake.rejects(START, "o1 has had 2 orchestrators and neither finished");

    fake.packets("merge");
    let failed = fake.super_code(VERIFY).assert().code(1);
    let report = String::from_utf8_lossy(&failed.get_output().stdout);
    assert!(
        report.starts_with(
            "An orchestrator did not finish its job: o1 (unfinished), o2 (unfinished). \
        Nothing is committed. The work is kept: the merged tree "
        ),
        "{report}"
    );
    fake.stdout_of(&["run", "--purpose", "tier-standard", "x"]);
    assert!(!disallows_agents(&fake.args().unwrap()));
}

#[test]
fn parallel_writers_get_distinct_trees_and_a_live_writer_blocks_merge() {
    let (fake, packets) = started(VALIDATION, &[]);
    let (run, tree) = &packets[0];
    let command = |args: &[&str]| as_orchestrator(&fake, "o1", *run, args);
    let writer = stdout(command(&["tree", "new", "--label", "docs"]));
    let path = writer.trim();
    assert!(path.ends_with("work-super-code/1/o1-w1"), "{path}");
    fs::write(Path::new(path).join("notes.md"), "out.txt\n").unwrap();
    let merged = stdout(command(&["tree", "merge", path]));
    assert_eq!(merged, "merged super-code/1/o1-w1\n");
    let notes = fs::read_to_string(tree.join("notes.md")).unwrap();
    assert_eq!(notes, "out.txt\n");

    let ask = || stdout(command(&["tree", "new"]));
    std::thread::scope(|scope| {
        let first = scope.spawn(ask);
        let second = scope.spawn(ask);
        assert_ne!(first.join().unwrap(), second.join().unwrap());
    });
    assert_eq!(fake.stdout_of(&["halt", "show"]), "");

    fake.set("sleep", "900");
    let packet = fake.job_file("o1");
    let env = [
        ("SUPER_CODE_PACKET", packet.to_str().unwrap()),
        ("SUPER_CODE_RUN", &run.to_string()),
    ];
    let dir = tree.to_str().unwrap();
    let work = ["run", "--purpose", "tier-standard", "--cwd", dir, "work"];
    let mut first = fake.spawn_with(&work, &env);
    wait_until("writer runs", || {
        fake.stdout_of(&["watch", "--once"])
            .contains("purpose=tier-standard")
    });
    rejected(command(&work), "give each parallel writer its own worktree");
    let subdir = tree.join("nested");
    fs::create_dir(&subdir).unwrap();
    rejected(
        command(&[
            "run",
            "--tier",
            "small",
            "--cwd",
            subdir.to_str().unwrap(),
            "write",
        ]),
        "give each parallel writer its own worktree",
    );
    fs::write(tree.join("out.txt"), "hello\n").unwrap();
    stdout(command(&["check", "fail", "N1", "--reason", "no notes"]));
    rejected(command(&["check", "done"]), "still writing");
    rejected(command(&["tree", "merge", path]), "still writing");
    finish(&fake, "o2", &packets[1], "hello\n");
    fake.rejects(
        &["packets", "wait", "1", "--timeout", "1"],
        "still at work after the timeout: o1",
    );
    fake.rejects(MERGE, "o1 still at work");
    first.kill().unwrap();
    first.wait().unwrap();
}

#[test]
fn verification_excludes_build_outputs_and_protects_the_only_copy() {
    let (fake, packets) = started_with_mode(VALIDATION, &[], "none");
    let tree = &packets[0].1;
    let excluded = [
        "__pycache__/out.cpython-314.pyc",
        "calc.egg-info/PKG-INFO",
        "a-cache-1.tmp",
    ];
    for file in excluded.into_iter().chain(["b-cache.tmp"]) {
        let path = tree.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x").unwrap();
    }
    fs::write(tree.join("café notes.txt"), "hello\n").unwrap();
    edit_table(&fake, &[("never: [", "never: [\"*-cache-*.tmp\", ")]);
    fake.rejects(VERIFY, "it is not merged; run `super-code packets merge 1`");
    let merged = fake.merge_work(&packets, "out.txt", "hello\n");
    assert!(merged.starts_with("merged job=1 tree=") && merged.contains("packets=o1,o2\n"));
    for file in excluded {
        assert_has(&merged, &[&format!("left_out packet=o1 file={file}\n")]);
    }
    assert_has(
        &fake.packets("verify"),
        &[
            "o1 \"Hello file\": done_with_shortfalls. Pattern not recorded; workers: none.",
            "   M1 pass  run by super-code on the merged tree\n   N1 not met: no notes file\n",
            "Outside super-code: none seen.\nDecisions, by policy ",
            "  o1: pattern not recorded; step-ups none\n    run 1 purpose code-orchestration ",
            // The fake vendor reports another model than the config asks for.
            "Departures:\n  run 1 asked for sonnet and ran claude-haiku-5-5\n",
            "and ran claude-haiku-5-5\nCommitted: ",
            " on super-code/1/merged.\nNew files: b-cache.tmp, café notes.txt, out.txt.\n",
            "New files left out: __pycache__/out.cpython-314.pyc, a-cache-1.tmp, calc.egg-info/PKG-INFO.\n",
            "\n\nClean-up of job 1, from ",
            "  - Not applied: config-orchestration.yaml says `apply: none`, so the result stays on the branch super-code/1/merged.\n",
            "\nKept: the result is not on your branch, so the job's worktrees stay in ",
            "/1 and its branches under super-code/1/; `super-code packets remove 1` removes them.\n",
        ],
    );
    assert_eq!(
        fake.git("log -1 --format=%B super-code/1/merged"),
        "Write out.txt.\n\nValidated by super-code, job 1: every must passes on the merged tree.\n\n\
         o1 \"Hello file\": 1/1 musts proved by command, 0 by the orchestrator's word.\n  \
         N1 not met: no notes file\n\n\
         o2 \"Notes\": 1/1 musts proved by command, 0 by the orchestrator's word.\n  \
         N1 not met: no notes file\n\nNew files: b-cache.tmp, café notes.txt, out.txt.\n\
         New files left out: __pycache__/out.cpython-314.pyc, a-cache-1.tmp, calc.egg-info/PKG-INFO.\n\n",
        "the validated commit's message"
    );
    let parent = fake.git("rev-parse super-code/1/merged^");
    assert_eq!(parent, fake.git("rev-parse refs/super-code/1/base"));
    assert_eq!(
        git(&fake, &["show", "super-code/1/merged:café notes.txt"]),
        "hello\n"
    );
    assert_eq!(fake.git("log --format=%s"), "base\n");
    assert!(!fake.project_file("out.txt").exists());
    for args in [MERGE, VERIFY] {
        fake.rejects(args, "it is verified and committed already");
    }
    fake.rejects(
        &["packets", "remove", "1"],
        "its result exists only on the branch super-code/1/merged: it was neither committed \
        onto your branch nor pushed, so removing would lose it; `super-code packets remove 1 \
        --force` removes it anyway",
    );
    assert!(fake.path("work-super-code/1/merged").is_dir());
    let stray = tree.parent().unwrap().join(".DS_Store");
    fs::write(&stray, "x").unwrap();
    let removed = fake.stdout_of(&["packets", "remove", "1", "--force"]);
    assert_eq!(removed, "removed job=1 worktrees=3 branches=3\n");
    assert!(stray.is_file());
    assert_eq!(fake.git("branch --list super-code/*"), "");
    assert_eq!(fake.stdout_of(&["halt", "show"]), "");
}

#[test]
fn a_conflicting_merge_requires_resolution_and_escalates_failing_checks_before_commit() {
    let (fake, packets) = started(VALIDATION, &[("out.txt", "start\n")]);
    finish(&fake, "o1", &packets[0], "hello one\n");
    finish(&fake, "o2", &packets[1], "hello two\n");
    let conflict = fake.super_code(MERGE).assert().code(1).stdout("out.txt\n");
    assert_has(
        &stderr_of(conflict.get_output()),
        &["merging o2 conflicts in the files above"],
    );
    fake.rejects(MERGE, "has conflicts; resolve them");
    let resume = &["packets", "merge", "1", "--continue"];
    fake.rejects(resume, "still hold conflict markers");
    let tree = packets[0].1.parent().unwrap().join("merged");
    fs::write(tree.join("out.txt"), "nope\n").unwrap();
    assert!(fake.stdout_of(resume).ends_with("packets=o1,o2\n"));

    let failed = fake.super_code(VERIFY).assert().code(1);
    let report = String::from_utf8_lossy(&failed.get_output().stdout);
    assert!(
        report.starts_with(&format!(
            "A must fails on the merged tree: o1 M1, o2 M1. 4 agent(s) were given it on the \
         merged tree, and it still fails. Nothing is committed. The work is kept: the \
         merged tree {} on the branch super-code/1/merged, and each orchestrator's \
         worktree beside it.\n",
            tree.display()
        )),
        "{report}"
    );
    assert_has(
        &report,
        &[
            "M1 FAIL on the merged tree (passed in o1's tree): exit 1 (expected 0)",
            ", cost not reported).\nFix 3 on the merged tree: run ",
        ],
    );
    for tier in ["tier-strong", "tier-frontier"] {
        let run = format!(" ({tier}) was given o1 M1, o2 M1; it ended completed (");
        assert_eq!(report.matches(&run).count(), 2, "{report}");
    }
    let prompt = fake.read_job("verify/fix-1.md");
    assert_has(
        &prompt,
        &["- o1 M1 `grep -q hello out.txt`:\n    exit 1 (expected 0)\n"],
    );
    fake.set("act", "echo 'hello both' > out.txt\n");
    let report = fake.packets("verify");
    assert_has(
        &report,
        &[
            "   M1 pass  run by super-code on the merged tree\n",
            "\nFix 1 on the merged tree: run ",
            "\nCommitted: ",
        ],
    );
    assert!(!report.contains("FAIL"));
    assert_eq!(fake.git("show super-code/1/result:out.txt"), "hello both\n");
}

#[test]
fn verification_distinguishes_manual_evidence_from_rerun_commands() {
    let checks = r#"
  - { id: M2, check: "`kept.txt` names the file.", observe: "`kept.txt` has a single line." }
negotiable:
  - { id: N2, check: "`out.txt` exists.", run: test -f out.txt }
  - { id: N3, check: "`notes.md` exists.", run: test -f notes.md }
  - { id: N4, check: "`out.txt` is unmerged.", run: 'test "${PWD##*/}" != merged' }"#;
    let (fake, packets) = started(&VALIDATION.replace("negotiable:", checks), &[]);
    let command = |args: &[&str]| as_orchestrator(&fake, "o1", packets[0].0, args);
    stdout(command(&["run", "--tier", "small", "read files"]));
    stdout(command(&["run", "--resume", "3", "review files"]));
    for (id, (run, _)) in ["o1", "o2"].iter().zip(&packets) {
        let pass = ["check", "pass", "M2", "--evidence", "kept.txt:1 says kept"];
        stdout(as_orchestrator(&fake, id, *run, &pass));
    }
    fake.merge_work(&packets, "out.txt", "hello\n");
    assert_has(
        &fake.packets("verify"),
        &[
            "(resumed 1 time(s))",
            "M2 pass  orchestrator's word: kept.txt:1 says kept",
            "N2 pass  run by super-code",
            "N3 not met: exit 1",
            "N4 FAIL on the merged tree",
        ],
    );
}

#[test]
fn a_packet_cannot_borrow_another_packets_tree_or_parallel_checkout() {
    let (fake, packets) = started(VALIDATION, &[]);
    let (owner, root) = &packets[0];
    let writer = stdout(as_orchestrator(&fake, "o1", *owner, &["tree", "new"]));
    // The receipt directory can also contain files left by a file manager.
    fs::write(fake.job_file("worktrees/.DS_Store"), "metadata").unwrap();
    let subdir = root.join("source");
    fs::create_dir(&subdir).unwrap();
    let alias = fake.project_file("alias");
    std::os::unix::fs::symlink(root, &alias).unwrap();
    for path in [root.as_path(), &subdir, &alias, Path::new(writer.trim())] {
        rejected(
            as_orchestrator(
                &fake,
                "o2",
                packets[1].0,
                &[
                    "run",
                    "--tier",
                    "small",
                    "--cwd",
                    path.to_str().unwrap(),
                    "Write",
                ],
            ),
            "belongs to packet o1",
        );
    }
    assert_eq!(fake.calls(), 2);
    stdout(as_orchestrator(
        &fake,
        "o1",
        *owner,
        &["run", "--tier", "small", "--cwd", writer.trim(), "Write"],
    ));
    assert_eq!(fake.calls(), 3);
}

#[test]
fn concurrent_writers_cannot_share_an_external_directory_across_packets() {
    let (fake, packets) = started(VALIDATION, &[]);
    let path = fake.path("separate");
    fs::create_dir(&path).unwrap();
    let args = [
        "run",
        "--tier",
        "standard",
        "--cwd",
        path.to_str().unwrap(),
        "Write",
    ];
    let launch = |index: usize| {
        let packet = format!("o{}", index + 1);
        fake.command(&args)
            .env("SUPER_CODE_PACKET", fake.job_file(&packet))
            .env("SUPER_CODE_RUN", packets[index].0.to_string())
            .stderr(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap()
    };
    fake.set("hold", "");
    let mut first = launch(0);
    let mut second = launch(1);
    wait_until("one refused writer", || {
        first.try_wait().unwrap().is_some() || second.try_wait().unwrap().is_some()
    });
    fake.release();
    let results = [
        first.wait_with_output().unwrap(),
        second.wait_with_output().unwrap(),
    ];
    assert_eq!(results.iter().filter(|r| r.status.success()).count(), 1);
    let refused = results.iter().find(|r| !r.status.success()).unwrap();
    assert!(stderr_of(refused).contains("writes in"), "{refused:?}");
    assert_eq!(fake.calls(), 3);

    fake.set("act", "super-code pause database");
    assert!(!launch(0).wait().unwrap().success());
    let denied = launch(1).wait_with_output().unwrap();
    assert!(!denied.status.success());
    assert_has(&stderr_of(&denied), &["paused", "database"]);
    assert_eq!(fake.calls(), 4);
}
