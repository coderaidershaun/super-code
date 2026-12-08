//! Provides the rule for new files in a job's commits — a file git does not ignore is
//! committed unless it matches a pattern of cache or build output — to support work that
//! may create files so that what tools leave behind never reaches the job's branch.

use std::path::Path;

use super::git::{GitError, git};

/// The new files of a worktree, split by the rule.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewFiles {
    /// Staged, to be committed.
    pub kept: Vec<String>,
    /// Not staged: cache or build output, or outside what the caller allows.
    pub left_out: Vec<String>,
    /// Those of `left_out` that are no cache or build output: files the
    /// caller does not allow, which the work may all the same depend on.
    pub refused: Vec<String>,
}

impl NewFiles {
    /// The lines a commit message gets: the new files committed and left out.
    #[must_use]
    pub fn message_lines(&self) -> String {
        let mut text = String::new();
        if !self.kept.is_empty() {
            text.push_str(&format!("New files: {}.\n", self.kept.join(", ")));
        }
        if !self.left_out.is_empty() {
            text.push_str(&format!(
                "New files left out: {}.\n",
                self.left_out.join(", ")
            ));
        }
        text
    }
}

/// True when `name` matches `pattern`, where `*` stands for any run of characters.
fn glob(pattern: &str, name: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    let [first, middle @ .., last] = parts.as_slice() else {
        return pattern == name;
    };
    let Some(mut rest) = name.strip_prefix(first) else {
        return false;
    };
    for part in middle {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.len() >= last.len() && rest.ends_with(last)
}

/// True when `path` is cache or build output by `never`: a pattern that ends
/// in `/` names a folder anywhere in the path; any other names a file.
#[must_use]
pub fn is_never(path: &str, never: &[String]) -> bool {
    let components: Vec<&str> = path.split('/').collect();
    let (file, folders) = components.split_last().unwrap_or((&"", &[]));
    never.iter().any(|pattern| match pattern.strip_suffix('/') {
        Some(folder) => folders.iter().any(|name| glob(folder, name)),
        None => glob(pattern, file),
    })
}

/// Stages each new file of the worktree `dir` that git does not ignore, is
/// not on `never`, and that `allowed` accepts; the others stay unstaged.
///
/// # Errors
/// [`GitError`].
pub fn stage_new(
    dir: &Path,
    never: &[String],
    allowed: &dyn Fn(&str) -> bool,
) -> Result<NewFiles, GitError> {
    // `-z` gives each name as it is, also one with a quote or a line end.
    let listed = git(dir, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    let mut files = NewFiles::default();
    for path in listed.split('\0').filter(|path| !path.is_empty()) {
        if is_never(path, never) {
            files.left_out.push(path.to_owned());
        } else if allowed(path) {
            files.kept.push(path.to_owned());
        } else {
            files.left_out.push(path.to_owned());
            files.refused.push(path.to_owned());
        }
    }
    for chunk in files.kept.chunks(100) {
        let mut add = vec!["add", "--"];
        add.extend(chunk.iter().map(String::as_str));
        git(dir, &add)?;
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn never() -> Vec<String> {
        [
            "__pycache__/",
            "*.pyc",
            "node_modules/",
            "*.egg-info/",
            ".DS_Store",
        ]
        .map(str::to_owned)
        .to_vec()
    }

    #[test]
    fn caches_and_build_output_are_never_new_work() {
        assert!(is_never("__pycache__/calc.cpython-314.pyc", &never()));
        assert!(is_never("src/__pycache__/a.txt", &never()));
        assert!(is_never("web/node_modules/x/index.js", &never()));
        assert!(is_never("calc.egg-info/PKG-INFO", &never()));
        assert!(is_never("docs/.DS_Store", &never()));
        assert!(!is_never("stats.py", &never()));
        assert!(!is_never("src/pycache.rs", &never()));
    }

    #[test]
    fn a_star_matches_any_run() {
        assert!(glob("*.pyc", "a.pyc"));
        assert!(glob("a*b*c", "aXbYc"));
        assert!(!glob("*.pyc", "a.py"));
        assert!(glob("target", "target"));
    }
}
