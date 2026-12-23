//! Provides real Git scenarios for snapshots and hooks, to support validated commits
//! so that tracked files survive and output left by checks stays out.

use std::fs;

use crate::support::job::{VALIDATION, hook, merged, packets_of, ready, started};
use crate::support::{assert_has, stdout};

#[test]
fn launch_recovers_if_the_parent_dies_after_git_creates_the_base_or_worktree() {
    for operation in ["update-ref refs/super-code/1/base", "worktree add"] {
        let fake = ready(VALIDATION);
        crate::support::job::commit_base(&fake);
        fake.write("draft", "in the snapshot");
        // Interrupt the CLI after Git succeeded but before control returns
        // to the launcher. All commands here use the disposable checkout.
        fake.install_script(
            "git",
            &format!(
                r#"#!/bin/sh
export PATH=/usr/bin:/bin
git "$@" || exit $?
case "$*" in
    *"{operation} "*) if mkdir "$FAKE_STATE/interrupted" 2>/dev/null; then kill -KILL "$PPID"; fi ;;
esac
"#
            ),
        );
        fake.super_code(&["packets", "start", "1"])
            .assert()
            .failure();
        assert!(fake.path("state/interrupted").is_dir());
        let base = fake.git("rev-parse refs/super-code/1/base");
        fake.write("draft", "later edits");
        let packets = fake.start_job();
        assert_eq!(fake.git("rev-parse refs/super-code/1/base"), base);
        for (_, tree) in packets {
            assert_eq!(
                fs::read_to_string(tree.join("draft")).unwrap(),
                "in the snapshot"
            );
        }
        assert_eq!(fake.read("draft"), "later edits");
    }
}

#[test]
fn a_snapshot_stops_when_git_cannot_supply_the_original_index() {
    let fake = ready(VALIDATION);
    crate::support::job::commit_base(&fake);
    fake.install_script(
        "git",
        r#"#!/bin/sh
case "$*" in
    *"--git-path index") printf '%s\n' "$FAKE_STATE"; exit 0 ;;
esac
exec /usr/bin/git "$@"
"#,
    );
    let failed = fake
        .super_code(&["packets", "start", "1"])
        .assert()
        .failure();
    assert_has(
        &String::from_utf8_lossy(&failed.get_output().stderr),
        &["copy the Git index"],
    );
    assert_eq!(fake.git("for-each-ref refs/super-code/1"), "");
    fake.assert_no_trees();
}

#[test]
fn the_base_keeps_ignored_tracked_files_and_leaves_the_index_intact() {
    let fake = ready(VALIDATION);
    fake.git("init -q");
    fake.write(".gitignore", "local.cfg\n");
    fake.write("local.cfg", "kept\n");
    fake.write("staged.cfg", "staged\n");
    fake.git("add -f .gitignore local.cfg");
    fake.git("commit -qm base");
    fake.write(".gitignore", "local.cfg\nstaged.cfg\n");
    fake.git("add -f staged.cfg");
    fake.write("local.cfg", "edited\n");
    let index = fake.git("diff --cached");
    fake.start_job();
    let base = |file: &str| fake.git(&format!("show refs/super-code/1/base:{file}"));
    assert_eq!(base("staged.cfg"), "staged\n");
    assert_eq!(base("local.cfg"), "edited\n");
    let diff = fake.git("diff --name-status HEAD refs/super-code/1/base -- local.cfg");
    assert_eq!(diff, "M\tlocal.cfg\n");
    assert_eq!(fake.git("diff --cached"), index);
}

#[test]
fn verification_can_resume_after_a_hook_refusal() {
    let fake = merged(VALIDATION, &[]);
    let error = "lint: out.txt is not allowed";
    let refusing = hook(&fake, &format!("#!/bin/sh\necho '{error}'\nexit 1\n"));
    let head = fake.git("rev-parse HEAD");
    let refusal = fake.refused(&["packets", "verify", "1"], 1);
    assert_has(
        &refusal,
        &["the repository's hooks refused the commit", error],
    );
    assert_eq!(fake.git("rev-parse HEAD"), head);
    fs::remove_file(refusing).unwrap();
    fake.verify_has("Committed: ");
    fake.deliver("merge");
    assert_ne!(fake.git("rev-parse HEAD"), head);
}

#[test]
fn a_hook_rewrite_is_added_while_check_output_is_discarded() {
    let checking = VALIDATION.replace(
        "run: grep -q hello out.txt",
        "run: test -z \"$GIT_DIR\" && { case \"$PWD\" in */merged) echo left >> kept.txt ;; esac; grep -q hello out.txt; }",
    );
    let (fake, packets) = started(&checking, &[]);
    fake.merge_work(&packets, "out.txt", "hello");
    hook(
        &fake,
        "#!/bin/sh\n[ \"$(tail -c 1 out.txt)\" = \"\" ] && exit 0\necho >> out.txt\necho 'fixed end of out.txt'\nexit 1\n",
    );
    let mut verify = fake.super_code(&["packets", "verify", "1"]);
    verify.env("GIT_DIR", fake.path("elsewhere/.git"));
    assert_has(
        &stdout(verify),
        &[
            " A hook rewrote out.txt and they were added.",
            "   M1 pass  run by super-code on the merged tree\n",
        ],
    );
    fake.deliver("merge");
    assert_eq!(fake.git("show HEAD:out.txt"), "hello\n");
    assert_eq!(fake.git("show HEAD:kept.txt"), "kept\n");
}

#[test]
fn a_nested_project_runs_checks_in_its_folder_and_merges_the_whole_repository() {
    let fake = ready(VALIDATION);
    fake.write("../.gitignore", "/bin/\n/state/\n/store/\n/codex-home/\n");
    fake.write("../shared.txt", "shared\n");
    fake.git("init -q -b main ..");
    fake.git("-C .. add -A");
    fake.git("-C .. commit -qm base");
    let trees = tempfile::tempdir().unwrap();
    let mut start = fake.super_code(&["packets", "start", "1"]);
    start.env("SUPER_CODE_TREES", trees.path());
    let packets = packets_of(&stdout(start));
    fake.wait_for_runs_to_end();
    let work = &packets[0].1;
    assert!(work.ends_with("1/o1/work"), "{}", work.display());
    fs::write(work.join("../beside.txt"), "new\n").unwrap();
    fake.merge_work(&packets, "out.txt", "hello\n");
    fake.verify_has("   M1 pass  run by super-code on the merged tree\n");
    fake.deliver("merge");
    let files = fake.git("ls-tree -r --full-tree --name-only HEAD");
    assert_has(&files, &["work/out.txt\n", "beside.txt\n", "shared.txt\n"]);
}
