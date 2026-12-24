//! Provides the repository name and host a project records under, to support one
//! central database for every project so that a person can find a repository's runs
//! by the name the world knows it by, and tell its clones apart by machine.

use std::path::Path;

use crate::packets::git::git_in;

/// The repository of the project at `root`: `git config super-code.repo` when
/// set, else the path of the `origin` remote without host, credentials or
/// `.git` (`owner/name`), else the name of the folder.
pub(super) fn repo_of(root: &Path) -> String {
    let output = git_in(root)
        .args(["config", "--local", "--get-regexp"])
        .arg(r"^(super-code\.repo|remote\.origin\.url)$")
        .output();
    let text = output
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .unwrap_or_default();
    let setting = |key: &str| {
        text.lines()
            .filter_map(|line| line.split_once(' '))
            .find(|(name, _)| *name == key)
            .map(|(_, value)| value.trim().to_owned())
    };
    setting("super-code.repo")
        .filter(|name| !name.is_empty())
        .or_else(|| setting("remote.origin.url").and_then(|url| repo_name(&url)))
        .or_else(|| {
            last_part(
                &root
                    .canonicalize()
                    .unwrap_or_else(|_| root.to_path_buf())
                    .to_string_lossy(),
            )
        })
        .unwrap_or_else(|| "-".to_owned())
}

/// The repository a remote URL names, as `owner/name`: the path of an
/// `https://`, `ssh://` or `git://` URL, or of scp-like `git@host:owner/name`,
/// without the host or anything before it, where a user and token would be;
/// of a local path, only its last part, so no home folder is recorded.
pub(super) fn repo_name(url: &str) -> Option<String> {
    let url = url.trim().split(['?', '#']).next().unwrap_or_default();
    let path = match url.split_once("://") {
        Some(("file", path)) => return last_part(path),
        Some((_, rest)) => rest.split_once('/').map_or("", |(_, path)| path),
        None => match url.split_once(':') {
            Some((host, path)) if !host.contains('/') => path,
            _ => return last_part(url),
        },
    };
    let path = trimmed(path).trim_start_matches(['/', '~']);
    (!path.is_empty()).then(|| path.to_owned())
}

/// The last part of a path, without `.git`.
fn last_part(path: &str) -> Option<String> {
    trimmed(path)
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

fn trimmed(path: &str) -> &str {
    let path = path.trim_end_matches('/');
    path.strip_suffix(".git")
        .unwrap_or(path)
        .trim_end_matches('/')
}

/// The machine's host name, without its domain.
pub(super) fn host() -> String {
    whoami::hostname()
        .ok()
        .and_then(|name| name.split('.').next().map(str::to_owned))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "-".to_owned())
}

/// Process numbers are local to a boot. Keep only a fingerprint, scoped
/// to this host. Unavailable identifiers fall back to process checks.
pub(super) fn boot() -> Option<&'static str> {
    static BOOT: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    BOOT.get_or_init(|| {
        let id = crate::process::boot_id()?;
        let name = host();
        if id.trim().is_empty() || name == "-" {
            return None;
        }
        Some(format!(
            "{}:{}",
            name,
            crate::packets::sha256(id.trim().as_bytes())
        ))
    })
    .as_deref()
}

/// A process number can belong to unrelated work after a reboot.
/// Only positive evidence from the same host supersedes a liveness check.
pub(super) fn rebooted(recorded: Option<&str>) -> bool {
    let Some((host, past)) = recorded.and_then(|id| id.rsplit_once(':')) else {
        return false;
    };
    boot()
        .and_then(|id| id.rsplit_once(':'))
        .is_some_and(|(current, now)| host == current && past != now)
}
