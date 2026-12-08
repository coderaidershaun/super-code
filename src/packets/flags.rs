//! Provides the reading of a `-U0` diff for the flags it adds and removes — `SMELL:`,
//! `SAFETY:`, `WARNING:` and `HAZARD:` comments — to support flags that stay while their
//! problem is in the code so that no clean-up pass deletes a warning, and every label a
//! pass leaves is found by a program, not taken on its word.

/// The comment markers of flags that stay while their problem is in the code.
const FLAGS: [&str; 4] = ["smell:", "safety:", "warning:", "hazard:"];
/// How a comment line starts, in the languages a job is likely to touch.
const COMMENT_STARTS: [&str; 7] = ["//", "#", "/*", "*", "--", ";", "<!--"];

pub(super) fn is_comment(line: &str) -> bool {
    let line = line.trim_start();
    COMMENT_STARTS.iter().any(|start| line.starts_with(start))
}

/// The flag marker of a comment line, when it holds one.
pub(super) fn flag_of(line: &str) -> Option<&'static str> {
    if !is_comment(line) {
        return None;
    }
    let lower = line.to_lowercase();
    FLAGS.into_iter().find(|flag| lower.contains(flag))
}

/// The flag a comment line opens with, `SMELL:` and its text, in capitals
/// as the flags are written; `None` for a line that only mentions one.
#[must_use]
pub fn opening_flag(line: &str) -> Option<&str> {
    if !is_comment(line) {
        return None;
    }
    let text = line
        .trim_start()
        .trim_start_matches(['/', '#', '*', '-', ';', '!', '<'])
        .trim_start();
    FLAGS
        .iter()
        .any(|flag| text.starts_with(&flag.to_uppercase()))
        .then(|| {
            text.trim_end()
                .trim_end_matches("*/")
                .trim_end_matches("-->")
                .trim_end()
        })
}

/// One file's part of a `-U0` diff: the lines it removes and adds, each with
/// its number in the old or the new file.
#[derive(Default)]
pub(super) struct FileDiff {
    pub(super) path: String,
    pub(super) removed: Vec<(usize, String)>,
    pub(super) added: Vec<(usize, String)>,
}

/// The first line and the number of lines of one side of a hunk header,
/// written `3,2`, or `3` for one line.
fn hunk_side(text: &str) -> (usize, usize) {
    let side = text.split(' ').next().unwrap_or_default();
    let (start, count) = side.split_once(',').unwrap_or((side, "1"));
    (start.parse().unwrap_or(0), count.parse().unwrap_or(1))
}

pub(super) fn parse_diff(diff: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    let (mut old_line, mut new_line) = (0, 0);
    // The lines the current hunk still removes and adds. While it has some, a
    // line is content whatever it looks like: a removed `-- x` reads `--- x`,
    // which outside a hunk is the header of a file.
    let (mut removing, mut adding) = (0, 0);
    for line in diff.lines() {
        let file = files.last_mut();
        if let (Some(file), Some(text), true) = (file, line.strip_prefix('-'), removing > 0) {
            file.removed.push((old_line, text.to_owned()));
            old_line += 1;
            removing -= 1;
            continue;
        }
        let file = files.last_mut();
        if let (Some(file), Some(text), true) = (file, line.strip_prefix('+'), adding > 0) {
            file.added.push((new_line, text.to_owned()));
            new_line += 1;
            adding -= 1;
            continue;
        }
        if let Some(path) = line.strip_prefix("--- ") {
            files.push(FileDiff {
                path: path.strip_prefix("a/").unwrap_or(path).to_owned(),
                ..FileDiff::default()
            });
        } else if let Some(path) = line.strip_prefix("+++ ") {
            // A new file's old side is /dev/null; its path is the new side.
            if let Some(file) = files.last_mut().filter(|file| file.path == "/dev/null") {
                file.path = path.strip_prefix("b/").unwrap_or(path).to_owned();
            }
        } else if let Some(hunk) = line.strip_prefix("@@ -") {
            (old_line, removing) = hunk_side(hunk);
            (new_line, adding) = hunk
                .split_once(" +")
                .map_or((0, 0), |(_, new)| hunk_side(new));
        }
    }
    files
}

/// The flags a diff adds, as `path:line text`; a flag that only replaces a
/// removed flag of the same kind in its file is a rewording, not a label.
pub(super) fn added_flags(diffs: &[FileDiff]) -> Vec<String> {
    let mut labels = Vec::new();
    for file in diffs {
        let mut replaced: Vec<&'static str> = file
            .removed
            .iter()
            .filter_map(|(_, text)| flag_of(text))
            .collect();
        for (number, text) in &file.added {
            let Some(marker) = flag_of(text) else {
                continue;
            };
            if let Some(found) = replaced.iter().position(|flag| *flag == marker) {
                replaced.remove(found);
                continue;
            }
            labels.push(format!("{}:{number} {}", file.path, text.trim()));
        }
    }
    labels
}

pub(super) fn comments_only(diffs: &[FileDiff]) -> bool {
    diffs.iter().all(|file| {
        file.removed.is_empty()
            && file
                .added
                .iter()
                .all(|(_, text)| text.trim().is_empty() || is_comment(text))
    })
}

/// Each flag that `diff` (a `-U0` diff from the last commit) removes while
/// the code it flags stays. A flag may go with its code: when the first line
/// of code after it in the old file is removed too. A flag that is reworded,
/// or moved within its file, is kept: an added line holds the same marker.
/// `old_text` gives the old file of a path.
pub(super) fn flag_faults(
    diffs: &[FileDiff],
    old_text: &dyn Fn(&str) -> Option<String>,
) -> Vec<String> {
    let mut faults = Vec::new();
    for file in diffs {
        let flagged: Vec<&(usize, String)> = file
            .removed
            .iter()
            .filter(|(_, text)| flag_of(text).is_some())
            .collect();
        if flagged.is_empty() {
            continue;
        }
        let old = old_text(&file.path).unwrap_or_default();
        let old_lines: Vec<&str> = old.lines().collect();
        let removed_numbers: Vec<usize> = file.removed.iter().map(|(number, _)| *number).collect();
        let mut kept: Vec<&'static str> = file
            .added
            .iter()
            .filter_map(|(_, text)| flag_of(text))
            .collect();
        for (number, text) in flagged {
            let flagged_code = old_lines
                .iter()
                .enumerate()
                .skip(*number)
                .find(|(_, line)| !line.trim().is_empty() && !is_comment(line))
                .map(|(index, _)| index + 1);
            if flagged_code.is_some_and(|code| removed_numbers.contains(&code)) {
                continue;
            }
            let marker = flag_of(text).unwrap_or_default();
            if let Some(found) = kept.iter().position(|flag| *flag == marker) {
                kept.remove(found);
                continue;
            }
            faults.push(format!(
                "removes the flag `{}` at {}:{number} while the code it flags stays",
                text.trim(),
                file.path
            ));
        }
    }
    faults
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "\
fn keep() {}

// SMELL: this reads the viewer's fields directly.
fn reads_fields() {}

// SAFETY: the index is checked above.
fn unsafe_bit() {}
";

    fn removed_flags(diff: &str) -> Vec<String> {
        flag_faults(&parse_diff(diff), &|_| Some(OLD.to_owned()))
    }

    /// Kept as a unit test: a lens's work is discarded on what this parser reads
    /// from a `-U0` diff, and each case below is a shape of diff (a reworded flag,
    /// a flag fixed with its code, a `--` comment that looks like a file header)
    /// that would take a whole job with an agent to reach from the command line.
    #[test]
    fn the_diff_is_read_whole_and_a_flag_may_go_only_with_its_code() {
        let diff = "--- a/a.rs\n+++ b/a.rs\n@@ -3 +3 @@\n-// SAFETY: old words.\n+// SAFETY: new words.\n@@ -8,0 +9 @@\n+// SMELL: reads globals; the callers set them.\n--- /dev/null\n+++ b/c.rs\n@@ -0,0 +1 @@\n+fn c() {}\n";
        let diffs = parse_diff(diff);
        assert_eq!(
            added_flags(&diffs),
            vec!["a.rs:9 // SMELL: reads globals; the callers set them."],
            "the labels are the flags a change adds; a reworded flag is none"
        );
        assert_eq!(diffs[1].path, "c.rs", "a new file is named by its new path");
        assert!(
            !comments_only(&diffs),
            "a change with code is not comments only"
        );

        let fixed = "--- a/a.rs\n+++ b/a.rs\n@@ -3,2 +3 @@\n-// SMELL: this reads the viewer's fields directly.\n-fn reads_fields() {}\n+fn reads_fields() { viewer.fields() }\n";
        assert_eq!(
            removed_flags(fixed),
            Vec::<String>::new(),
            "a flag fixed in place with its code may go"
        );
        let kept = "--- a/a.rs\n+++ b/a.rs\n@@ -4 +4 @@\n-fn reads_fields() {}\n+fn reads_fields() { viewer.fields() }\n";
        assert_eq!(
            removed_flags(kept),
            Vec::<String>::new(),
            "code changed under a kept flag"
        );
        let only_flag = "--- a/a.rs\n+++ b/a.rs\n@@ -3 +2,0 @@\n-// SMELL: this reads the viewer's fields directly.\n";
        assert_eq!(
            removed_flags(only_flag),
            vec![
                "removes the flag `// SMELL: this reads the viewer's fields directly.` at a.rs:3 \
                 while the code it flags stays"
            ],
            "a flag removed without its code"
        );
        let with_code = "--- a/a.rs\n+++ b/a.rs\n@@ -3,2 +2,0 @@\n-// SMELL: this reads the viewer's fields directly.\n-fn reads_fields() {}\n";
        assert_eq!(
            removed_flags(with_code),
            Vec::<String>::new(),
            "a flag removed with its code"
        );
        let reworded = "--- a/a.rs\n+++ b/a.rs\n@@ -6 +6 @@\n-// SAFETY: the index is checked above.\n+// SAFETY: `check` proves the index is in bounds.\n";
        assert_eq!(
            removed_flags(reworded),
            Vec::<String>::new(),
            "a reworded flag stays a flag"
        );

        // In SQL, Lua or Haskell a comment starts `--`, so its removal reads `--- ...`.
        let old = |_: &str| Some("-- WARNING: drops the table.\nDROP TABLE x;\n".to_owned());
        let diff =
            "--- a/a.sql\n+++ b/a.sql\n@@ -1 +1 @@\n--- WARNING: drops the table.\n+++ quiet\n";
        let diffs = parse_diff(diff);
        assert_eq!(
            diffs.len(),
            1,
            "a removed `--` line is content, not a file header"
        );
        assert_eq!(
            diffs[0].added,
            vec![(1, "++ quiet".to_owned())],
            "an added `++` line is content"
        );
        assert_eq!(
            flag_faults(&diffs, &old),
            vec![
                "removes the flag `-- WARNING: drops the table.` at a.sql:1 while the code it \
                 flags stays"
            ],
            "a `--` flag removed without its code"
        );

        assert_eq!(
            flag_of("    eprintln!(\"warning: {reason}\");"),
            None,
            "a string is no flag"
        );
        assert_eq!(
            flag_of("    # Hazard: deletes the cache"),
            Some("hazard:"),
            "a `#` flag"
        );
    }
}
