//! Provides Git snapshots, worktrees and commits, to support isolated jobs
//! so that agents work away from the person's checkout and index.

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

/// Returns git's stdout, trimmed except for NUL-separated paths, or the error with its stderr.
///
/// # Errors
/// [`GitError`] when git cannot start or exits with a failure.
pub fn git(dir: &Path, args: &[&str]) -> Result<String, GitError> {
    checked(dir, args, None)
}

fn checked(dir: &Path, args: &[&str], index: Option<&Path>) -> Result<String, GitError> {
    let done = output(dir, args, index)?;
    if done.status.success() {
        let output = String::from_utf8_lossy(&done.stdout);
        return Ok(if output.ends_with('\0') {
            output.into_owned()
        } else {
            output.trim().to_owned()
        });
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

/// Initialize only a new project. A bare, inaccessible or damaged repository
/// must not turn into another repository nested inside it.
///
/// # Errors
/// [`GitError`] when inspection or initialization fails.
pub fn ensure_repository(dir: &Path) -> Result<(), GitError> {
    let args = ["rev-parse", "--is-inside-work-tree"];
    let inspect = command(dir, &args, None).env("LC_ALL", "C").output();
    let problem = |reason| GitError {
        args: args.join(" "),
        dir: dir.to_owned(),
        reason,
    };
    let inspected = inspect.map_err(|error| problem(error.to_string()))?;
    if inspected.status.success() {
        return match inspected.stdout.starts_with(b"true") {
            true => Ok(()),
            false => Err(problem("the project is outside a working tree".to_owned())),
        };
    }
    let reason = String::from_utf8_lossy(&inspected.stderr);
    if !reason.starts_with("fatal: not a git repository")
        || dir
            .ancestors()
            .any(|path| path.join(".git").symlink_metadata().is_ok())
    {
        return Err(problem(reason.trim().replace('\n', " ")));
    }
    git(dir, &["init", "--quiet", "--initial-branch=main"]).map(|_| ())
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
    let own = git(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
    )?;
    // An unborn repository can have no index yet. Other failures must
    // stop the snapshot before it silently omits ignored, tracked files.
    if let Err(error) = fs::copy(&own, &index)
        && (error.kind() != std::io::ErrorKind::NotFound
            || fs::symlink_metadata(&own).is_ok()
            || git(dir, &["rev-parse", "--verify", "-q", "HEAD"]).is_ok())
    {
        let _ = fs::remove_file(&index);
        return Err(GitError {
            args: "add -A".to_owned(),
            dir: dir.to_path_buf(),
            reason: format!("cannot copy the Git index {own}: {error}"),
        });
    }
    let tree = checked(dir, &["add", "-A"], Some(&index))
        .and_then(|_| checked(dir, &["write-tree"], Some(&index)));
    // A file left in the system's temporary folder harms nothing.
    let _ = fs::remove_file(&index);
    tree
}

/// Copy just the requested paths from a private snapshot into a new tree.
/// The temporary index starts empty so unrelated staged files stay private.
pub(crate) fn selected_tree(dir: &Path, source: &str, paths: &[&str]) -> Result<String, GitError> {
    let index = scratch_path("initial");
    let write = || {
        let options = ["--literal-pathspecs", "restore", "--staged"];
        for chunk in paths.chunks(100) {
            let mut restore = options.to_vec();
            restore.extend(["--source", source, "--"]);
            restore.extend(chunk);
            checked(dir, &restore, Some(&index))?;
        }
        checked(dir, &["write-tree"], Some(&index))
    };
    let tree = write();
    let _ = fs::remove_file(index);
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

/// Push a named local branch explicitly, without forcing remote history.
///
/// # Errors
/// A refusal or connection failure from git.
pub fn push(dir: &Path, remote: &str, local: &str, remote_branch: &str) -> Result<(), String> {
    let spec = format!("refs/heads/{local}:refs/heads/{remote_branch}");
    network(
        dir,
        &["push", "-q", "--no-follow-tags", "--", remote, &spec],
    )
    .map(|_| ())
}

/// Runs a remote operation without interactive credential prompts. The
/// error excludes remote URLs, which can contain credentials.
///
/// # Errors
/// A launch or exit failure from git.
pub(crate) fn network(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = command(dir, args, None);
    command.env("GIT_TERMINAL_PROMPT", "0");
    if std::env::var_os("GIT_SSH_COMMAND").is_none() {
        command.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    let done = command.output().map_err(|error| error.to_string())?;
    if done.status.success() {
        return Ok(String::from_utf8_lossy(&done.stdout).trim().to_owned());
    }
    Err(format!(
        "git {} failed ({}). Check access, remote branches and repository hooks",
        args[0], done.status
    ))
}

/// True when `branch` is already part of `HEAD` in `dir`.
#[must_use]
pub fn is_merged(dir: &Path, branch: &str) -> bool {
    git(dir, &["merge-base", "--is-ancestor", branch, "HEAD"]).is_ok()
}
