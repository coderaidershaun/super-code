//! Provides the scope of a job's clean-up — the files the job changed, and the
//! flags no lens may remove — to support lenses that improve only the job's own code
//! so that a clean-up never grows into a change nobody validated or asked for.

use std::path::Path;

use super::git::{GitError, git};

/// The comment markers of flags that stay while their problem is in the code.
const FLAGS: [&str; 4] = ["smell:", "safety:", "warning:", "hazard:"];
/// How a comment line starts, in the languages a job is likely to touch.
const COMMENT_STARTS: [&str; 7] = ["//", "#", "/*", "*", "--", ";", "<!--"];

/// What the job changed, from its base to the validated commit.
#[derive(Debug, Clone, Default)]
pub struct JobChange {
    /// Every file the job added, changed or deleted.
    pub files: Vec<String>,
    /// The files the job added.
    pub added: Vec<String>,
    /// Lines added plus lines removed.
    pub lines: u64,
}

/// One lens's change, staged in the worktree.
#[derive(Debug, Clone, Default)]
pub struct LensChange {
    /// Each file with its status letter: M, D or T.
    pub files: Vec<(char, String)>,
    pub added: u64,
    pub removed: u64,
    /// The files that are new in the worktree: never part of the change.
    pub left_out: Vec<String>,
}

impl LensChange {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

fn name_status(text: &str) -> Vec<(char, String)> {
    text.lines()
        .filter_map(|line| {
            let (status, path) = line.split_once('\t')?;
            Some((status.chars().next()?, path.to_owned()))
        })
        .collect()
}

/// Added and removed lines of a `--numstat` listing; a binary file counts 0.
fn numstat(text: &str) -> (u64, u64) {
    text.lines().fold((0, 0), |(added, removed), line| {
        let mut parts = line.split('\t');
        let count = |part: Option<&str>| part.and_then(|part| part.parse::<u64>().ok());
        let plus = count(parts.next()).unwrap_or(0);
        let minus = count(parts.next()).unwrap_or(0);
        (added + plus, removed + minus)
    })
}

/// # Errors
/// [`GitError`].
pub fn job_change(dir: &Path, base: &str, validated: &str) -> Result<JobChange, GitError> {
    let listed = git(
        dir,
        &["diff", "--name-status", "--no-renames", base, validated],
    )?;
    let files = name_status(&listed);
    let counted = git(dir, &["diff", "--numstat", "--no-renames", base, validated])?;
    let (added, removed) = numstat(&counted);
    Ok(JobChange {
        added: files
            .iter()
            .filter(|(status, _)| *status == 'A')
            .map(|(_, path)| path.clone())
            .collect(),
        files: files.into_iter().map(|(_, path)| path).collect(),
        lines: added + removed,
    })
}

/// Stages what a lens changed in the files the worktree `dir` tracks, and
/// describes it. A new file is never staged: a lens makes no file, and what
/// its tools leave behind, such as a cache of compiled code, is not work.
///
/// # Errors
/// [`GitError`].
pub fn stage_lens_change(dir: &Path) -> Result<LensChange, GitError> {
    git(dir, &["add", "-u"])?;
    let left_out = git(dir, &["ls-files", "--others", "--exclude-standard"])?;
    let listed = git(
        dir,
        &["diff", "--cached", "--name-status", "--no-renames", "HEAD"],
    )?;
    let counted = git(
        dir,
        &["diff", "--cached", "--numstat", "--no-renames", "HEAD"],
    )?;
    let (added, removed) = numstat(&counted);
    Ok(LensChange {
        files: name_status(&listed),
        added,
        removed,
        left_out: left_out.lines().map(str::to_owned).collect(),
    })
}

/// Each file of `lens` outside the job's scope: a lens may change a file the
/// job changed, and delete a file the job added; nothing else.
#[must_use]
pub fn out_of_scope(job: &JobChange, lens: &LensChange) -> Vec<String> {
    lens.files
        .iter()
        .filter_map(|(status, path)| {
            let fault = match status {
                'D' if job.added.contains(path) => return None,
                'D' => format!("deletes {path}, which the job did not add"),
                'A' => format!("adds {path}, a file the job did not make"),
                _ if job.files.contains(path) => return None,
                _ => format!("changes {path}, which the job did not change"),
            };
            Some(fault)
        })
        .collect()
}

fn is_comment(line: &str) -> bool {
    let line = line.trim_start();
    COMMENT_STARTS.iter().any(|start| line.starts_with(start))
}

/// The flag marker of a comment line, when it holds one.
fn flag_of(line: &str) -> Option<&'static str> {
    if !is_comment(line) {
        return None;
    }
    let lower = line.to_lowercase();
    FLAGS.into_iter().find(|flag| lower.contains(flag))
}

/// One file's part of a `-U0` diff: the old line numbers it removes with
/// their text, and the lines it adds.
#[derive(Default)]
struct FileDiff {
    path: String,
    removed: Vec<(usize, String)>,
    added: Vec<String>,
}

fn parse_diff(diff: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    let mut old_line = 0;
    for line in diff.lines() {
        if let Some(path) = line.strip_prefix("--- ") {
            files.push(FileDiff {
                path: path.strip_prefix("a/").unwrap_or(path).to_owned(),
                ..FileDiff::default()
            });
        } else if line.starts_with("+++ ") {
            continue;
        } else if let Some(hunk) = line.strip_prefix("@@ -") {
            let start = hunk.split([',', ' ']).next().unwrap_or("0");
            old_line = start.parse().unwrap_or(0);
        } else if let Some(file) = files.last_mut() {
            if let Some(text) = line.strip_prefix('-') {
                file.removed.push((old_line, text.to_owned()));
                old_line += 1;
            } else if let Some(text) = line.strip_prefix('+') {
                file.added.push(text.to_owned());
            }
        }
    }
    files
}

/// Each flag that `diff` (a `-U0` diff from the last commit) removes while
/// the code it flags stays. A flag may go with its code: when the first line
/// of code after it in the old file is removed too. A flag that is reworded,
/// or moved within its file, is kept: an added line holds the same marker.
/// `old_text` gives the old file of a path.
#[must_use]
pub fn removed_flags(diff: &str, old_text: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    let mut faults = Vec::new();
    for file in parse_diff(diff) {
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
        let mut kept: Vec<&'static str> =
            file.added.iter().filter_map(|text| flag_of(text)).collect();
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

/// The faults of the staged change in `dir` by the scope rule and the flag
/// rule; none when the lens kept to both.
///
/// # Errors
/// [`GitError`].
pub fn faults(dir: &Path, job: &JobChange, lens: &LensChange) -> Result<Vec<String>, GitError> {
    let mut faults = out_of_scope(job, lens);
    let diff = git(dir, &["diff", "--cached", "-U0", "--no-renames", "HEAD"])?;
    let old_text = |path: &str| git(dir, &["show", &format!("HEAD:{path}")]).ok();
    faults.extend(removed_flags(&diff, &old_text));
    Ok(faults)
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

    fn old(_: &str) -> Option<String> {
        Some(OLD.to_owned())
    }

    #[test]
    fn a_lens_keeps_to_the_jobs_files() {
        let job = JobChange {
            files: vec!["a.rs".to_owned(), "new.rs".to_owned()],
            added: vec!["new.rs".to_owned()],
            lines: 10,
        };
        let lens = LensChange {
            files: vec![
                ('M', "a.rs".to_owned()),
                ('D', "new.rs".to_owned()),
                ('M', "b.rs".to_owned()),
                ('A', "c.rs".to_owned()),
            ],
            ..LensChange::default()
        };
        assert_eq!(
            out_of_scope(&job, &lens),
            vec![
                "changes b.rs, which the job did not change",
                "adds c.rs, a file the job did not make"
            ]
        );
    }

    #[test]
    fn a_flag_may_go_only_with_its_code() {
        let only_flag = "--- a/a.rs\n+++ b/a.rs\n@@ -3 +2,0 @@\n-// SMELL: this reads the viewer's fields directly.\n";
        let faults = removed_flags(only_flag, &old);
        assert_eq!(
            faults,
            vec![
                "removes the flag `// SMELL: this reads the viewer's fields directly.` at a.rs:3 \
                 while the code it flags stays"
            ]
        );
        let with_code = "--- a/a.rs\n+++ b/a.rs\n@@ -3,2 +2,0 @@\n-// SMELL: this reads the viewer's fields directly.\n-fn reads_fields() {}\n";
        assert_eq!(removed_flags(with_code, &old), Vec::<String>::new());
        let reworded = "--- a/a.rs\n+++ b/a.rs\n@@ -6 +6 @@\n-// SAFETY: the index is checked above.\n+// SAFETY: `check` proves the index is in bounds.\n";
        assert_eq!(removed_flags(reworded, &old), Vec::<String>::new());
    }

    #[test]
    fn a_string_that_says_warning_is_no_flag() {
        assert_eq!(flag_of("    eprintln!(\"warning: {reason}\");"), None);
        assert_eq!(flag_of("    # Hazard: deletes the cache"), Some("hazard:"));
    }

    #[test]
    fn numstat_counts_lines_and_skips_binary_files() {
        assert_eq!(numstat("3\t1\ta.rs\n-\t-\tlogo.png\n"), (3, 1));
    }
}
