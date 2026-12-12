//! Provides a mixed-language flag scan, to support code reviews so that the
//! report counts only real flags and skips ignored and non-code files.

#[test]
fn smells_lists_each_flag_comment_in_every_language_and_counts_them() {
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
    let project = crate::codebase::tree(&files);
    assert_eq!(
        project.stdout_of(&["smells"]),
        "q.sql:1 HAZARD: drops the table.\n\
         src/lib.rs:1 SMELL: reads a global.\n\
         tool.py:2 SAFETY: x is never zero.\n\
         web/app.ts:1 WARNING: runs twice.\n\
         Flags: 4\n",
        "each flag comment, sorted, then the count"
    );
}
