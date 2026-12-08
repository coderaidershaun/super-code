//! Provides the test of `super-code smells` — every flag comment left in the source
//! files, in any language `codebase` knows, and nothing that only mentions one or that
//! git ignores — to support agents that leave a labelled flaw so that each one can be
//! found again.

use std::fs;

use assert_cmd::Command;
use tempfile::tempdir;

#[test]
fn smells_lists_each_flag_comment_in_every_language_and_counts_them() {
    let dir = tempdir().expect("tempdir");
    let files = [
        (
            "src/lib.rs",
            "// SMELL: reads a global.\nfn a() {}\n/// Says what SMELL: means, not a flag.\n",
        ),
        ("tool.py", "x = 1\n# SAFETY: x is never zero.\n"),
        ("q.sql", "-- HAZARD: drops the table.\nselect 1;\n"),
        ("web/app.ts", "  /* WARNING: runs twice.\n"),
        ("notes.md", "// SMELL: not a source file.\n"),
        ("build/out.rs", "// SMELL: ignored by git.\n"),
        (".gitignore", "/build\n"),
    ];
    for (path, text) in files {
        let file = dir.path().join(path);
        fs::create_dir_all(file.parent().expect("parent")).expect("dirs");
        fs::write(file, text).expect("write");
    }

    let assert = Command::cargo_bin("super-code")
        .expect("binary")
        .arg("smells")
        .current_dir(dir.path())
        .assert()
        .success();

    assert_eq!(
        String::from_utf8_lossy(&assert.get_output().stdout),
        "q.sql:1 HAZARD: drops the table.\n\
         src/lib.rs:1 SMELL: reads a global.\n\
         tool.py:2 SAFETY: x is never zero.\n\
         web/app.ts:1 WARNING: runs twice.\n\
         Flags: 4\n",
        "each flag comment, sorted, then the count"
    );
}
