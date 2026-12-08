//! Provides the scope of a job's clean-up — the files the job changed, the callers a
//! recorded move of its code explains, and the flags no lens may remove — to support
//! lenses that resolve problems in the job's own code so that a clean-up never grows
//! into a change nobody validated or asked for.

use std::path::Path;

use super::flags::{FileDiff, added_flags, comments_only, flag_faults, parse_diff};
use super::git::{GitError, git};
use super::newfiles::stage_new;
use super::testfiles::is_test_path;

/// What the job changed, from its base to the validated commit.
#[derive(Debug, Clone, Default)]
pub struct JobChange {
    /// Every file the job added, changed or deleted.
    pub files: Vec<String>,
    /// The files the job added.
    pub added: Vec<String>,
    /// Lines added plus lines removed.
    pub lines: u64,
    /// The diff itself, in which a recorded move must name what it moved.
    pub text: String,
}

/// One lens's change, staged in the worktree.
#[derive(Debug, Clone, Default)]
pub struct LensChange {
    /// Each file with its status letter: A, M, D or T.
    pub files: Vec<(char, String)>,
    pub added: u64,
    pub removed: u64,
    /// The new files of the worktree that are not part of the change.
    pub left_out: Vec<String>,
    /// Those of `left_out` that the lens may not add, and are no cache or
    /// build output.
    pub refused: Vec<String>,
}

/// What a lens may do beyond the job's own files.
#[derive(Debug, Clone, Copy, Default)]
pub struct Allowance<'a> {
    /// Each move, split, merge or rename the lens recorded, as (from, to).
    pub moves: &'a [(String, String)],
    /// It may change a file outside the job's diff that follows from a move.
    pub outside: bool,
    /// It may add files (the new-file rule chose which were staged).
    pub new_files: bool,
    /// It may add lines, and remove none, in a test file outside the job's
    /// diff: to merge a test into an older one, or to register a new file.
    pub test_additions: bool,
}

/// A staged change judged by the scope and flag rules.
#[derive(Debug, Clone, Default)]
pub struct Checked {
    pub faults: Vec<String>,
    /// The files changed outside the job's diff, each explained by a move.
    pub outside: Vec<String>,
    /// Each flag the change adds, as `path:line text`: the labels it left.
    pub labels: Vec<String>,
    /// True when the change only adds comment or blank lines.
    pub comments_only: bool,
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
    let text = git(dir, &["diff", "--no-renames", base, validated])?;
    Ok(JobChange {
        text,
        added: files
            .iter()
            .filter(|(status, _)| *status == 'A')
            .map(|(_, path)| path.clone())
            .collect(),
        files: files.into_iter().map(|(_, path)| path).collect(),
        lines: added + removed,
    })
}

/// Stages what a lens changed: every change of a tracked file, and each new
/// file that git does not ignore, is not on `never`, and that `allowed`
/// accepts. Other new files, such as a cache its tools wrote, are left out.
///
/// # Errors
/// [`GitError`].
pub fn stage_lens_change(
    dir: &Path,
    never: &[String],
    allowed: &dyn Fn(&str) -> bool,
) -> Result<LensChange, GitError> {
    git(dir, &["add", "-u"])?;
    let new = stage_new(dir, never, allowed)?;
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
        left_out: new.left_out,
        refused: new.refused,
    })
}

/// True when a recorded move explains the change of a file outside the job:
/// the move names something of the job's diff, the file loses a line that
/// names what moved, and gains a line that names where it went.
fn follows_move(file: &FileDiff, job: &JobChange, moves: &[(String, String)]) -> bool {
    moves.iter().any(|(from, to)| {
        !from.trim().is_empty()
            && !to.trim().is_empty()
            && from != to
            && job.text.contains(from.as_str())
            && file
                .removed
                .iter()
                .any(|(_, line)| line.contains(from.as_str()))
            && file
                .added
                .iter()
                .any(|(_, line)| line.contains(to.as_str()))
    })
}

/// The faults of `lens` by the scope rule: a lens may change a file the job
/// changed and delete a file the job added; with `allowance`, also add the
/// new files that were staged, and change a file outside the job that a
/// recorded move explains. Returns the faults and those outside files.
fn scope(
    job: &JobChange,
    lens: &LensChange,
    diffs: &[FileDiff],
    allowance: Allowance<'_>,
) -> (Vec<String>, Vec<String>) {
    let mut faults = Vec::new();
    let mut outside = Vec::new();
    for (status, path) in &lens.files {
        match status {
            'D' if job.added.contains(path) => {}
            'D' => faults.push(format!("deletes {path}, which the job did not add")),
            'A' if allowance.new_files => {}
            'A' => faults.push(format!("adds {path}, a file the job did not make")),
            _ if job.files.contains(path) => {}
            _ => {
                let diff = diffs.iter().find(|diff| &diff.path == path);
                let explained = allowance.outside
                    && diff.is_some_and(|diff| follows_move(diff, job, allowance.moves));
                let added_to_test = allowance.test_additions
                    && is_test_path(path)
                    && diff.is_some_and(|diff| diff.removed.is_empty());
                match explained || added_to_test {
                    true => outside.push(path.clone()),
                    false if allowance.test_additions => faults.push(format!(
                        "changes {path}, which the job did not change; outside the job's diff \
                         you may only add lines to a test file"
                    )),
                    false if allowance.outside => faults.push(format!(
                        "changes {path}, which the job did not change, and no recorded move \
                         or rename of the job's code explains it"
                    )),
                    false => faults.push(format!("changes {path}, which the job did not change")),
                }
            }
        }
    }
    (faults, outside)
}

/// Judges the staged change in `dir` by the scope rule and the flag rule,
/// and finds the labels it leaves.
///
/// # Errors
/// [`GitError`].
pub fn check(
    dir: &Path,
    job: &JobChange,
    lens: &LensChange,
    allowance: Allowance<'_>,
) -> Result<Checked, GitError> {
    let diff = git(dir, &["diff", "--cached", "-U0", "--no-renames", "HEAD"])?;
    let diffs = parse_diff(&diff);
    let (mut faults, outside) = scope(job, lens, &diffs, allowance);
    let old_text = |path: &str| git(dir, &["show", &format!("HEAD:{path}")]).ok();
    faults.extend(flag_faults(&diffs, &old_text));
    Ok(Checked {
        faults,
        outside,
        labels: added_flags(&diffs),
        comments_only: comments_only(&diffs),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job() -> JobChange {
        JobChange {
            files: vec!["a.rs".to_owned(), "new.rs".to_owned()],
            added: vec!["new.rs".to_owned()],
            lines: 10,
            text: "+pub fn helper() {}\n".to_owned(),
        }
    }

    fn lens() -> LensChange {
        LensChange {
            files: vec![
                ('M', "a.rs".to_owned()),
                ('D', "new.rs".to_owned()),
                ('M', "b.rs".to_owned()),
                ('A', "c.rs".to_owned()),
            ],
            ..LensChange::default()
        }
    }

    const CALLER: &str =
        "--- a/b.rs\n+++ b/b.rs\n@@ -1 +1 @@\n-use crate::a::helper;\n+use crate::a::assist;\n";

    #[test]
    fn a_lens_keeps_to_the_jobs_files() {
        let (faults, outside) = scope(&job(), &lens(), &parse_diff(CALLER), Allowance::default());
        assert_eq!(
            faults,
            vec![
                "changes b.rs, which the job did not change",
                "adds c.rs, a file the job did not make"
            ]
        );
        assert!(outside.is_empty());
    }

    #[test]
    fn a_recorded_move_of_the_jobs_code_explains_a_caller_outside_the_job() {
        let renamed = [("helper".to_owned(), "assist".to_owned())];
        let allowance = Allowance {
            moves: &renamed,
            outside: true,
            new_files: true,
            test_additions: false,
        };
        let (faults, outside) = scope(&job(), &lens(), &parse_diff(CALLER), allowance);
        assert!(faults.is_empty(), "{faults:?}");
        assert_eq!(outside, vec!["b.rs"]);
        let older = [("main".to_owned(), "start".to_owned())];
        let allowance = Allowance {
            moves: &older,
            ..allowance
        };
        let (faults, _) = scope(&job(), &lens(), &parse_diff(CALLER), allowance);
        assert_eq!(
            faults.len(),
            1,
            "a name the job did not touch explains nothing"
        );
    }

    #[test]
    fn numstat_counts_lines_and_skips_binary_files() {
        assert_eq!(numstat("3\t1\ta.rs\n-\t-\tlogo.png\n"), (3, 1));
    }
}
