//! Provides delivery trials without an initial commit, to support new projects
//! so that validation can use local files without publishing them.

use std::fs;
use std::path::Path;

use super::{MERGE, PR, PR_MERGE, RESULT, VERIFY, status};
use crate::support::job::{VALIDATION, ready};
use crate::support::{Fake, assert_has};

fn prepare_second(fake: &Fake, validation: &str, change: impl FnOnce(&Path)) {
    let other = fake.project_file(".super-code/jobs/2");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("brief.md"), fake.read_job("brief.md")).unwrap();
    fs::write(other.join("orchestrators.txt"), "label=Other\n").unwrap();
    let run = |action| fake.stdout_of(&["packets", action, "2"]);
    run("new");
    let packet = other.join("o1");
    fs::write(
        packet.join("job.md"),
        "Write other.txt with the word hello.\n",
    )
    .unwrap();
    fs::write(
        packet.join("validation.yaml"),
        validation.replace("out.txt", "other.txt"),
    )
    .unwrap();
    run("ready");
    let runs = crate::support::job::packets_of(&run("start"));
    fake.wait_for_runs_to_end();
    let (owner, tree) = &runs[0];
    fs::write(tree.join("other.txt"), "hello again\n").unwrap();
    change(tree);
    for args in [
        &["check", "fail", "N1", "--reason", "no notes"][..],
        &["check", "done"],
    ] {
        fake.super_code(args)
            .env("SUPER_CODE_PACKET", &packet)
            .env("SUPER_CODE_RUN", owner.to_string())
            .assert()
            .success();
    }
    run("merge");
    run("verify");
}

#[test]
fn two_jobs_prepared_before_the_first_commit_can_merge_without_switching_master() {
    let validation = VALIDATION.replace("hello out.txt", "hello out.txt && test -f Cargo.toml");
    let fake = ready(&validation);
    fake.git("init -q --initial-branch=master");
    fake.write("Cargo.toml", "local manifest");
    fake.write("private", "staged");
    fake.git("add private");
    fake.write("private", "later edit");
    let packets = fake.start_job();
    fake.merge_work(&packets, "out.txt", "hello\n");
    fake.packets("verify");

    prepare_second(&fake, &validation, |_| {});
    let unrelated = fake.git("commit-tree super-code/1/result^{tree} -m External");
    fake.git(&format!("update-ref refs/heads/main {unrelated}"));
    fake.rejects(MERGE, "unrelated history");
    assert_eq!(fake.git("rev-parse main"), unrelated);
    fake.git(&format!("update-ref -d refs/heads/main {unrelated}"));
    assert_has(&fake.deliver("merge"), &["git switch", "main"]);
    fake.stdout_of(&["packets", "finish", "2", "merge"]);
    assert_eq!(fake.git("branch --show-current"), "master\n");
    assert_eq!(fake.git("show main:out.txt"), "hello\n");
    assert_eq!(fake.git("show main:other.txt"), "hello again\n");
    assert_eq!(fake.git("log main -- private Cargo.toml .super-code"), "");
    assert_eq!(fake.git("show :private"), "staged");
    assert_eq!(fake.read("private"), "later edit");
    assert!(!fake.project_file("out.txt").exists());
    fake.git("switch --no-overwrite-ignore main");
    assert_eq!(fake.read("Cargo.toml"), "local manifest");
    assert_eq!(fake.read("other.txt"), "hello again\n");
    fake.assert_no_trees();
}

#[test]
fn the_next_job_applies_deletions_and_edits_to_untracked_starter_files() {
    let validation = VALIDATION.replace("hello out.txt", "hello out.txt && test -f Cargo.toml");
    let fake = ready(&validation);
    fake.git("init -q --initial-branch=main");
    fake.write("Cargo.toml", "local manifest");
    fake.write("retire.txt", "obsolete");
    fake.write("edit.txt", "original");
    fake.write("draft", "staged");
    fake.git("add draft");
    fake.write("draft", "later edit");
    let packets = fake.start_job();
    fake.merge_work(&packets, "out.txt", "hello\n");
    fake.packets("verify");
    let checks = validation.replace(
        "test -f Cargo.toml",
        "test -f Cargo.toml && test ! -e retire.txt && grep -q revised edit.txt",
    );
    prepare_second(&fake, &checks, |tree| {
        fs::remove_file(tree.join("retire.txt")).unwrap();
        fs::write(tree.join("edit.txt"), "revised").unwrap();
    });
    fake.deliver("merge");
    let merge = &["packets", "finish", "2", "merge"];
    let before = fake.git("rev-parse main");
    fake.write("retire.txt", "user changes");
    fake.rejects(merge, "retire.txt");
    assert_eq!(fake.git("rev-parse main"), before);
    assert_eq!(fake.read("retire.txt"), "user changes");
    fake.write("retire.txt", "obsolete");
    fake.stdout_of(merge);
    assert_eq!(fake.read("edit.txt"), "revised");
    assert!(!fake.project_file("retire.txt").exists());
    assert_eq!(fake.git("show :draft"), "staged");
    assert_eq!(fake.read("draft"), "later edit");
    assert_eq!(fake.git("log main -- Cargo.toml draft .super-code"), "");
    assert_eq!(fake.git("diff --name-only HEAD"), "draft\n");
    fake.assert_no_trees();
}

#[test]
fn the_next_job_allows_an_identical_file_already_tracked_by_main() {
    let validation = VALIDATION.replace("hello out.txt", "hello out.txt && test -f Cargo.toml");
    let fake = ready(&validation);
    fake.git("init -q --initial-branch=main");
    fake.write("Cargo.toml", "local manifest");
    let packets = fake.start_job();
    fs::write(packets[0].1.join("Cargo.lock"), "shared").unwrap();
    fake.merge_work(&packets, "out.txt", "hello\n");
    fake.packets("verify");
    prepare_second(&fake, &validation, |tree| {
        fs::write(tree.join("Cargo.lock"), "shared").unwrap();
    });
    fake.deliver("merge");
    fake.stdout_of(&["packets", "finish", "2", "merge"]);
    assert_eq!(fake.read("Cargo.lock"), "shared");
    assert_eq!(
        fake.git("ls-tree -r --name-only main"),
        "Cargo.lock\nother.txt\nout.txt\n"
    );
    fake.assert_no_trees();
}

#[test]
fn first_job_checks_new_files_with_the_uncommitted_project_and_keeps_it_private() {
    let validation = VALIDATION.replace(
        "grep -q hello out.txt",
        "grep -q hello out.txt && grep -q example Cargo.toml && grep -q greet src/lib.rs",
    );
    let fake = ready(&validation);
    fs::create_dir(fake.project_file("src")).unwrap();
    let manifest = "[package]\nname = \"example\"\n";
    fake.write("Cargo.toml", manifest);
    fake.write("src/lib.rs", "pub fn greet() {}\n");
    fake.write("draft.txt", "private");
    let packets = fake.start_job();
    fake.merge_work(&packets, "out.txt", "hello\n");
    fake.write("Cargo.toml", "later edit");
    fake.git("branch super-code/1/result refs/super-code/1/base");
    fake.rejects(VERIFY, "result branch already exists");
    fake.git("branch -D super-code/1/result");
    // An older interrupted job has no saved preparation failure.
    fake.query::<String>("DELETE FROM clean_step WHERE step='prepare-error'");
    let calls = fake.calls();
    let report = fake.stdout_of(&["clean", "1"]);
    assert_eq!(fake.calls(), calls);
    assert_has(&report, &["local project files", "merge ", "keep "]);
    assert!(!report.contains("pr-merge "));
    assert_eq!(
        fake.git("ls-tree -r --name-only super-code/1/result"),
        "out.txt\n"
    );
    assert_eq!(
        fake.git("log super-code/1/result -- Cargo.toml src .super-code draft.txt"),
        ""
    );
    let calls = fake.calls();
    assert_has(&fake.stdout_of(&["clean", "1"]), &["local project files"]);
    assert_eq!(fake.calls(), calls);
    assert!(fake.deliver("keep").contains(RESULT));
    fake.rejects(PR, "local project files");
    fake.rejects(PR_MERGE, "local project files");
    fake.rejects(MERGE, "Cargo.toml");
    assert_eq!(fake.read("Cargo.toml"), "later edit");
    assert!(!fake.project_file("out.txt").exists());
    assert_eq!(fake.git("branch --list main"), "");
    fake.write("Cargo.toml", manifest);
    fake.deliver("merge");
    assert_eq!(fake.read("out.txt"), "hello\n");
    assert_eq!(fake.read("Cargo.toml"), manifest);
    assert_eq!(fake.git("ls-tree -r --name-only main"), "out.txt\n");
    assert_eq!(
        fake.git("log main -- Cargo.toml src .super-code draft.txt"),
        ""
    );
    fake.assert_no_trees();
}

#[test]
fn first_job_can_edit_project_files_without_committing_unrelated_work() {
    let validation = VALIDATION.replace(
        "grep -q hello out.txt",
        "grep -q hello src/lib.rs && grep -q example Cargo.toml",
    );
    let fake = ready(&validation);
    fs::create_dir(fake.project_file("src")).unwrap();
    fake.write("Cargo.toml", "[package]\nname = \"example\"\n");
    let original = "//! Provides a greeting.\npub fn greet() {}\n";
    let changed = "//! Provides a greeting.\npub fn greet() { println!(\"hello\"); }\n";
    fake.write("src/lib.rs", original);
    fake.write("draft.txt", "private");
    let packets = fake.start_job();
    fake.merge_work(&packets, "src/lib.rs", changed);
    fake.git("add draft.txt");
    fake.write("draft.txt", "later");
    fake.write("notes.txt", "untouched");
    let index = fake.git("ls-files --stage");
    fake.packets("verify");
    status(&fake, "awaiting_delivery");
    assert_eq!(fake.read("src/lib.rs"), original);
    assert_eq!(fake.git("show super-code/1/result:src/lib.rs"), changed);
    assert_eq!(
        fake.git("log super-code/1/result -- draft.txt notes.txt .super-code"),
        ""
    );
    assert_eq!(fake.git("ls-files --stage"), index);
    assert!(fake.deliver("keep").contains(RESULT));
    fake.assert_no_trees();

    fake.write("src/lib.rs", "later edit");
    fake.rejects(MERGE, "src/lib.rs");
    assert_eq!(fake.read("src/lib.rs"), "later edit");
    assert_eq!(fake.git("ls-files --stage"), index);
    assert_eq!(fake.git("branch --list main"), "");
    fake.git("add src/lib.rs");
    fake.write("src/lib.rs", original);
    fake.rejects(MERGE, "src/lib.rs");
    assert_eq!(fake.git("show :src/lib.rs"), "later edit");
    assert_eq!(fake.read("src/lib.rs"), original);
    assert_eq!(fake.git("branch --list main"), "");
    fake.git("rm --cached -f src/lib.rs");
    let merged = fake.deliver("merge");
    assert_eq!(fake.deliver("merge"), merged);
    assert_eq!(fake.read("src/lib.rs"), changed);
    assert_eq!(fake.git("show main:src/lib.rs"), changed);
    assert_eq!(fake.git("show :draft.txt"), "private");
    assert_eq!(fake.read("draft.txt"), "later");
    assert_eq!(fake.read("notes.txt"), "untouched");
    assert_eq!(fake.git("log main -- draft.txt notes.txt .super-code"), "");
    fake.assert_no_trees();
}
