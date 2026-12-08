//! Provides the git steps of a job — the base snapshot, worktrees, commits and
//! merges — to support orchestrators that work in their own copies so that no agent
//! writes into the person's working tree, and the person's index and branch are
//! never touched.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use super::newfiles::{NewFiles, stage_new};
use super::scratch_path;

/// A git step that failed for a reason other than a merge conflict.
#[derive(thiserror::Error, Debug)]
#[error("git {args} in {}: {reason}", dir.display())]
pub struct GitError {
    pub args: String,
    pub dir: PathBuf,
    pub reason: String,
}

/// The identity of the commits super-code makes for its own bookkeeping, so
/// that they never depend on, or claim, the person's identity.
const IDENTITY: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "super-code"),
    ("GIT_AUTHOR_EMAIL", ""),
    ("GIT_COMMITTER_NAME", "super-code"),
    ("GIT_COMMITTER_EMAIL", ""),
];

/// The variables by which git is told which repository to act on. Git sets
/// them for a hook, so a `super-code` started under a hook, as a test run by
/// a pre-push hook is, would otherwise act on the hook's repository and not
/// on the folder it was given.
pub const REPOSITORY_VARIABLES: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_PREFIX",
];

/// `git` in `dir`, deaf to an inherited choice of repository.
pub fn git_in(dir: &Path) -> Command {
    let mut command = Command::new("git");
    command.current_dir(dir);
    for variable in REPOSITORY_VARIABLES {
        command.env_remove(variable);
    }
    command
}

fn command(dir: &Path, args: &[&str], index: Option<&Path>) -> Command {
    let mut command = git_in(dir);
    command
        // Git prints a file name that is not ASCII as an escaped, quoted
        // string unless told otherwise; such a name names no file.
        .args(["-c", "core.quotePath=false"])
        .args(args)
        .envs(IDENTITY)
        .stdin(Stdio::null());
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    command
}

fn output(dir: &Path, args: &[&str], index: Option<&Path>) -> Result<Output, GitError> {
    command(dir, args, index)
        .output()
        .map_err(|error| GitError {
            args: args.join(" "),
            dir: dir.to_path_buf(),
            reason: error.to_string(),
        })
}

/// Runs git and returns its stdout, trimmed, or the error with its stderr.
///
/// # Errors
/// [`GitError`] when git cannot start or exits with a failure.
pub fn git(dir: &Path, args: &[&str]) -> Result<String, GitError> {
    checked(dir, args, None)
}

fn checked(dir: &Path, args: &[&str], index: Option<&Path>) -> Result<String, GitError> {
    let done = output(dir, args, index)?;
    if done.status.success() {
        return Ok(String::from_utf8_lossy(&done.stdout).trim().to_owned());
    }
    Err(GitError {
        args: args.join(" "),
        dir: dir.to_path_buf(),
        reason: String::from_utf8_lossy(&done.stderr)
            .trim()
            .replace('\n', " "),
    })
}

/// Runs git and returns its stdout as it is, for output such as a patch.
///
/// # Errors
/// [`GitError`] when git cannot start or exits with a failure.
pub fn git_raw(dir: &Path, args: &[&str]) -> Result<Vec<u8>, GitError> {
    let done = output(dir, args, None)?;
    if done.status.success() {
        return Ok(done.stdout);
    }
    Err(GitError {
        args: args.join(" "),
        dir: dir.to_path_buf(),
        reason: String::from_utf8_lossy(&done.stderr)
            .trim()
            .replace('\n', " "),
    })
}

/// True when `dir` is inside a git work tree.
#[must_use]
pub fn is_repository(dir: &Path) -> bool {
    git(dir, &["rev-parse", "--is-inside-work-tree"]).is_ok_and(|answer| answer == "true")
}

/// The git tree of everything in `dir` that git tracks or does not ignore,
/// written through a temporary index so that the index of `dir` is untouched.
///
/// # Errors
/// [`GitError`].
pub fn work_tree(dir: &Path) -> Result<String, GitError> {
    let index = scratch_path("index");
    // A copy of the index of `dir` is the start: with an empty one, `add -A`
    // would leave out every tracked file that an ignore rule matches, and a
    // snapshot would delete it from the job's branch.
    if let Ok(own) = git(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
    ) {
        // A repository with no index yet has nothing tracked to keep.
        let _ = fs::copy(own, &index);
    }
    let tree = checked(dir, &["add", "-A"], Some(&index))
        .and_then(|_| checked(dir, &["write-tree"], Some(&index)));
    // A file left in the system's temporary folder harms nothing.
    let _ = fs::remove_file(&index);
    tree
}

/// A commit of everything in `dir` that git tracks or does not ignore, made
/// through a temporary index so that the index of `dir` is untouched. Its
/// parent is `HEAD`, when there is one.
///
/// # Errors
/// [`GitError`].
pub fn snapshot(dir: &Path, message: &str) -> Result<String, GitError> {
    let tree = work_tree(dir)?;
    match git(dir, &["rev-parse", "--verify", "-q", "HEAD"]) {
        Ok(head) => git(dir, &["commit-tree", &tree, "-p", &head, "-m", message]),
        Err(_) => git(dir, &["commit-tree", &tree, "-m", message]),
    }
}

/// The top folder of the repository at `dir`.
///
/// # Errors
/// [`GitError`].
pub fn top(dir: &Path) -> Result<PathBuf, GitError> {
    git(dir, &["rev-parse", "--show-toplevel"]).map(PathBuf::from)
}

/// The top folder of the main worktree of the repository at `dir`, also when
/// `dir` is in one of its other worktrees.
///
/// # Errors
/// [`GitError`].
pub fn main_top(dir: &Path) -> Result<PathBuf, GitError> {
    let common = git(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let common = PathBuf::from(common);
    match common.parent() {
        Some(parent) if common.ends_with(".git") => Ok(parent.to_path_buf()),
        _ => top(dir),
    }
}

/// The folder that holds the worktrees of a project: `SUPER_CODE_TREES`, or a
/// folder beside the repository, so that no tool that walks up to find its
/// project root takes a worktree for part of the person's project.
#[must_use]
pub fn trees_root(top: &Path) -> PathBuf {
    if let Some(root) = std::env::var_os("SUPER_CODE_TREES").filter(|root| !root.is_empty()) {
        return PathBuf::from(root);
    }
    let name = top.file_name().map_or_else(
        || "project".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    top.parent()
        .unwrap_or(top)
        .join(format!("{name}-super-code"))
}

/// Makes the worktree `path` on a new branch `branch` at `commit`.
///
/// # Errors
/// [`GitError`].
pub fn add_worktree(repo: &Path, path: &Path, branch: &str, commit: &str) -> Result<(), GitError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| GitError {
            args: "worktree add".to_owned(),
            dir: parent.to_path_buf(),
            reason: error.to_string(),
        })?;
    }
    let path_text = path.display().to_string();
    git(
        repo,
        &["worktree", "add", "-q", "-b", branch, &path_text, commit],
    )
    .map(|_| ())
}

/// Commits the work in the worktree `dir` on its branch, when anything
/// changed: every change of a tracked file, and each new file that git does
/// not ignore and that is not on `never` (cache or build output). The message
/// lists the new files committed and left out.
///
/// # Errors
/// [`GitError`].
pub fn commit_all(dir: &Path, message: &str, never: &[String]) -> Result<NewFiles, GitError> {
    // From the top of the worktree: git lists new files only below the
    // folder it runs in, and `dir` may be a project inside the repository.
    let dir = &top(dir)?;
    git(dir, &["add", "-u"])?;
    let files = stage_new(dir, never, &|_| true)?;
    if git(dir, &["diff", "--cached", "--quiet"]).is_ok() {
        return Ok(files);
    }
    let lines = files.message_lines();
    let message = match lines.is_empty() {
        true => message.to_owned(),
        false => format!("{message}\n\n{lines}"),
    };
    git(dir, &["commit", "-q", "--no-verify", "-m", &message])?;
    Ok(files)
}

/// How a merge ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Merged {
    Clean,
    /// The files with conflict markers, left for a person or agent to resolve.
    Conflict(Vec<String>),
}

/// Merges `branch` into the worktree `dir`.
///
/// # Errors
/// [`GitError`] for a failure other than a conflict.
pub fn merge(dir: &Path, branch: &str, message: &str) -> Result<Merged, GitError> {
    let args = [
        "merge",
        "--no-ff",
        "--no-verify",
        "-q",
        "-m",
        message,
        branch,
    ];
    let done = output(dir, &args, None)?;
    if done.status.success() {
        return Ok(Merged::Clean);
    }
    let conflicted = git(dir, &["diff", "--name-only", "--diff-filter=U"])?;
    let files: Vec<String> = conflicted.lines().map(str::to_owned).collect();
    if files.is_empty() {
        return Err(GitError {
            args: args.join(" "),
            dir: dir.to_path_buf(),
            reason: String::from_utf8_lossy(&done.stderr)
                .trim()
                .replace('\n', " "),
        });
    }
    Ok(Merged::Conflict(files))
}

/// How the commit that marks a job's validation went.
#[derive(Debug, PartialEq, Eq)]
pub enum Committed {
    /// The hash of the commit, and the files a hook rewrote and that were
    /// added on the second try.
    Done {
        hash: String,
        rewritten: Vec<String>,
    },
    /// The repository's hooks refused it; their output, the end of it.
    Refused(String),
}

/// Makes one commit in the worktree `dir` that holds everything its branch
/// changed since `base`, so that the repository's hooks see the whole change.
/// When the hooks refuse, the branch is put back as it was.
///
/// # Errors
/// [`GitError`] for a failure of git itself.
pub fn commit_change(dir: &Path, base: &str, message: &str) -> Result<Committed, GitError> {
    let before = git(dir, &["rev-parse", "HEAD"])?;
    git(dir, &["reset", "-q", "--soft", base])?;
    let committed = commit_staged(dir, message)?;
    if let Committed::Refused(_) = committed {
        git(dir, &["reset", "-q", "--soft", &before])?;
    }
    Ok(committed)
}

/// Commits what is staged in `dir`, with the repository's hooks. A hook that
/// rewrites files has them added, and the commit is tried once more. The
/// files of `dir` are first put back to what is staged: only then is a file
/// that differs after the hooks one that a hook rewrote, and not one that a
/// check command left changed, which nobody staged or validated.
///
/// # Errors
/// [`GitError`] for a failure of git itself.
pub fn commit_staged(dir: &Path, message: &str) -> Result<Committed, GitError> {
    tidy(dir)?;
    let file = scratch_path("message");
    fs::write(&file, message).map_err(|error| GitError {
        args: "commit".to_owned(),
        dir: dir.to_path_buf(),
        reason: error.to_string(),
    })?;
    let file_text = file.display().to_string();
    let commit = ["commit", "-q", "--allow-empty", "-F", &file_text];
    let mut rewritten = Vec::new();
    let mut done = output(dir, &commit, None)?;
    if !done.status.success() {
        let changed = git(dir, &["diff", "--name-only"])?;
        rewritten = changed.lines().map(str::to_owned).collect();
        if !rewritten.is_empty() {
            let mut add = vec!["add", "--"];
            add.extend(rewritten.iter().map(String::as_str));
            git(dir, &add)?;
            done = output(dir, &commit, None)?;
        }
    }
    // A file left in the system's temporary folder harms nothing.
    let _ = fs::remove_file(&file);
    if done.status.success() {
        let hash = git(dir, &["rev-parse", "HEAD"])?;
        return Ok(Committed::Done { hash, rewritten });
    }
    let said =
        String::from_utf8_lossy(&done.stdout).into_owned() + &String::from_utf8_lossy(&done.stderr);
    Ok(Committed::Refused(super::runner::tail(said.trim(), 2000)))
}

/// Puts the worktree `dir` back to its last commit: every change, staged or
/// not, and every file git does not ignore and does not track, is gone.
///
/// # Errors
/// [`GitError`].
pub fn discard(dir: &Path) -> Result<(), GitError> {
    git(dir, &["reset", "-q", "--hard", "HEAD"])?;
    git(dir, &["clean", "-q", "-f", "-d"]).map(|_| ())
}

/// Puts the files of the worktree `dir` back to its index, and removes every
/// file git neither tracks nor ignores: what commands run there left behind.
///
/// # Errors
/// [`GitError`].
pub fn tidy(dir: &Path) -> Result<(), GitError> {
    git(dir, &["checkout", "-q", "--", "."])?;
    git(dir, &["clean", "-q", "-f", "-d"]).map(|_| ())
}

/// The remote a job's branch is pushed to: `origin`, or the only remote.
#[must_use]
pub fn push_remote(dir: &Path) -> Option<String> {
    let remotes = git(dir, &["remote"]).unwrap_or_default();
    let remotes: Vec<&str> = remotes.lines().filter(|line| !line.is_empty()).collect();
    if remotes.contains(&"origin") {
        return Some("origin".to_owned());
    }
    match remotes.as_slice() {
        [only] => Some((*only).to_owned()),
        _ => None,
    }
}

/// Pushes `local` to the branch `remote_branch` of `remote`, never by force,
/// and with the repository's hooks. Git may not ask for a password or a
/// passphrase, so a push that needs one fails instead of waiting.
///
/// # Errors
/// What git said when it refused or failed.
pub fn push(dir: &Path, remote: &str, local: &str, remote_branch: &str) -> Result<(), String> {
    let spec = format!("refs/heads/{local}:refs/heads/{remote_branch}");
    let mut command = command(dir, &["push", "-q", remote, &spec], None);
    command.env("GIT_TERMINAL_PROMPT", "0");
    if std::env::var_os("GIT_SSH_COMMAND").is_none() {
        command.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    let done = command.output().map_err(|error| error.to_string())?;
    if done.status.success() {
        return Ok(());
    }
    let said =
        String::from_utf8_lossy(&done.stdout).into_owned() + &String::from_utf8_lossy(&done.stderr);
    Err(super::runner::tail(said.trim(), 1000).replace('\n', " | "))
}

/// True when `branch` is already part of `HEAD` in `dir`.
#[must_use]
pub fn is_merged(dir: &Path, branch: &str) -> bool {
    git(dir, &["merge-base", "--is-ancestor", branch, "HEAD"]).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repository() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("tempdir");
        git(dir.path(), &["init", "-q"]).expect("init");
        fs::write(dir.path().join("a.txt"), "a\n").expect("write");
        git(dir.path(), &["add", "-A"]).expect("add");
        git(dir.path(), &["commit", "-q", "-m", "base"]).expect("commit");
        dir
    }

    #[test]
    fn a_snapshot_holds_untracked_work_and_leaves_the_index_alone() {
        let repo = repository();
        fs::write(repo.path().join("new.txt"), "new\n").expect("write");

        let commit = snapshot(repo.path(), "base").expect("snapshot");

        let files = git(repo.path(), &["ls-tree", "--name-only", &commit]).expect("ls-tree");
        assert_eq!(files, "a.txt\nnew.txt");
        let status = git(repo.path(), &["status", "--porcelain"]).expect("status");
        assert_eq!(status, "?? new.txt");
    }

    #[test]
    fn a_conflict_names_its_files() {
        let repo = repository();
        let base = snapshot(repo.path(), "base").expect("snapshot");
        let one = repo.path().join("one");
        let two = repo.path().join("two");
        add_worktree(repo.path(), &one, "one", &base).expect("one");
        add_worktree(repo.path(), &two, "two", &base).expect("two");
        fs::write(one.join("a.txt"), "one\n").expect("write");
        fs::write(two.join("a.txt"), "two\n").expect("write");
        commit_all(&one, "one", &[]).expect("commit");
        commit_all(&two, "two", &[]).expect("commit");

        assert_eq!(
            merge(&one, "two", "merge").expect("merge"),
            Merged::Conflict(vec!["a.txt".to_owned()])
        );
    }
}
