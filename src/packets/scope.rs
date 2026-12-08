//! Provides the scope of a job's clean-up — the files the job changed, and the flags no
//! change may remove — to support a clean-up held to the job's own code so that it never
//! grows into a change nobody validated or asked for.

use std::path::Path;

use super::flags::{flag_faults, parse_diff};
use super::git::{GitError, git};
use super::newfiles::stage_new;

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

/// A change staged in the worktree.
#[derive(Debug, Clone, Default)]
pub struct StagedChange {
    /// Each file with its status letter: A, M, D or T.
    pub files: Vec<(char, String)>,
    pub added: u64,
    pub removed: u64,
    /// The new files that may not be added, and are no cache or build output.
    pub refused: Vec<String>,
}

impl StagedChange {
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

/// Stages the worktree's change: every change of a tracked file, and each new
/// file that git does not ignore, is not on `never`, and that `allowed`
/// accepts. Other new files, such as a cache its tools wrote, are left out.
///
/// # Errors
/// [`GitError`].
pub fn stage_change(
    dir: &Path,
    never: &[String],
    allowed: &dyn Fn(&str) -> bool,
) -> Result<StagedChange, GitError> {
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
    Ok(StagedChange {
        files: name_status(&listed),
        added,
        removed,
        refused: new.refused,
    })
}

/// The faults of `change` by the scope rule: it may change a file the job
/// changed, delete a file the job added, and add the new files staging let
/// through.
fn scope(job: &JobChange, change: &StagedChange) -> Vec<String> {
    change
        .files
        .iter()
        .filter_map(|(status, path)| match status {
            'D' if job.added.contains(path) => None,
            'D' => Some(format!("deletes {path}, which the job did not add")),
            'A' => None,
            _ if job.files.contains(path) => None,
            _ => Some(format!(
                "changes {path}, which the job did not change; name it with --outside to keep it"
            )),
        })
        .collect()
}

/// The faults of the staged change in `dir` by the scope rule and the flag rule.
///
/// # Errors
/// [`GitError`].
pub fn check(dir: &Path, job: &JobChange, change: &StagedChange) -> Result<Vec<String>, GitError> {
    let diff = git(dir, &["diff", "--cached", "-U0", "--no-renames", "HEAD"])?;
    let mut faults = scope(job, change);
    let old_text = |path: &str| git(dir, &["show", &format!("HEAD:{path}")]).ok();
    faults.extend(flag_faults(&parse_diff(&diff), &old_text));
    Ok(faults)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_keeps_to_the_jobs_files() {
        let job = JobChange {
            files: vec!["a.rs".to_owned(), "new.rs".to_owned()],
            added: vec!["new.rs".to_owned()],
            lines: 10,
        };
        let change = StagedChange {
            files: vec![
                ('M', "a.rs".to_owned()),
                ('D', "new.rs".to_owned()),
                ('M', "b.rs".to_owned()),
                ('D', "old.rs".to_owned()),
            ],
            ..StagedChange::default()
        };
        assert_eq!(
            scope(&job, &change),
            vec![
                "changes b.rs, which the job did not change; name it with --outside to keep it",
                "deletes old.rs, which the job did not add"
            ]
        );
    }

    #[test]
    fn numstat_counts_lines_and_skips_binary_files() {
        assert_eq!(numstat("3\t1\ta.rs\n-\t-\tlogo.png\n"), (3, 1));
    }
}
