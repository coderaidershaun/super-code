//! Provides GitHub delivery through git and gh, to support retrying a choice
//! so that a rejected or queued merge never masquerades as a completed one.

use std::process::{Command, Stdio};

use serde::Deserialize;

use super::super::{JobPlace, job_error};
use super::prepare::Prepared;
use crate::error::Error;
use crate::packets::git;
use crate::store::Store;

const MAIN: &str = "refs/heads/main";
const FIELDS: &str = "url,state,headRefOid,baseRefName,isCrossRepository";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repository {
    merge_commit_allowed: bool,
    squash_merge_allowed: bool,
    rebase_merge_allowed: bool,
}

impl Repository {
    fn strategy(&self) -> Option<&'static str> {
        [
            (self.merge_commit_allowed, "--merge"),
            (self.squash_merge_allowed, "--squash"),
            (self.rebase_merge_allowed, "--rebase"),
        ]
        .into_iter()
        .find_map(|(allowed, flag)| allowed.then_some(flag))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pull {
    url: String,
    state: String,
    head_ref_oid: String,
    base_ref_name: String,
    is_cross_repository: bool,
}

struct Remote<'a> {
    job: &'a str,
    result: &'a Prepared,
    name: String,
    repository: String,
    head: String,
}

impl<'a> Remote<'a> {
    fn of(place: &'a JobPlace, result: &'a Prepared) -> Result<Self, Error> {
        let top = &result.top;
        let job = &place.job;
        let Some(name) = git::push_remote(top).filter(|remote| !remote.starts_with('-')) else {
            return Err(job_error(
                job,
                "set up origin or a single GitHub remote with main first. The result remains local",
            ));
        };
        let fetch = git::git(top, &["remote", "get-url", "--all", &name]).ok();
        let push = git::git(top, &["remote", "get-url", "--push", "--all", &name]).ok();
        let mirrored = git::git(
            top,
            &[
                "config",
                "--bool",
                "--get",
                &format!("remote.{name}.mirror"),
            ],
        );
        let Some(url) = push.filter(|url| {
            Some(url) == fetch.as_ref()
                && url.lines().count() == 1
                && !matches!(mirrored.as_deref(), Ok("true"))
        }) else {
            return Err(job_error(
                job,
                "delivery needs a single non-mirror remote URL for both fetch and push",
            ));
        };
        let repository =
            repository(&url).ok_or_else(|| job_error(job, "use a GitHub HTTPS or SSH remote"))?;
        Ok(Self {
            job,
            result,
            name,
            repository,
            head: format!("super-code/{job}-{}", &result.tip[..12]),
        })
    }

    fn failed(&self, reason: &str) -> Error {
        job_error(
            self.job,
            &format!(
                "{reason}. The checked result is safe on {}",
                self.result.branch
            ),
        )
    }

    fn gh(&self, args: &[&str]) -> Result<String, Error> {
        let mut cmd = Command::new("gh");
        cmd.args(args)
            .current_dir(&self.result.top)
            .stdin(Stdio::null())
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_REPO", &self.repository);
        for key in git::REPOSITORY_VARIABLES {
            cmd.env_remove(key);
        }
        let output = cmd
            .output()
            .map_err(|e| self.failed(&format!("cannot run the GitHub CLI (gh): {e}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(self.failed(&format!(
                "gh {} {} failed: {}",
                args[0],
                args[1],
                stderr.trim().replace('\n', " ")
            )));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    fn json<T: serde::de::DeserializeOwned>(&self, args: &[&str]) -> Result<T, Error> {
        serde_json::from_str(&self.gh(args)?)
            .map_err(|_| self.failed("gh returned an unreadable response"))
    }

    fn network(&self, args: &[&str]) -> Result<String, Error> {
        git::network(&self.result.top, args).map_err(|error| self.failed(&error))
    }

    /// Confirm the parent is already public. Otherwise even a clean worktree
    /// can contain unrelated local commits that the user never asked to send.
    fn check_base(&self, remote_main: &str) -> Result<(), Error> {
        let top = &self.result.top;
        let includes = || {
            git::git(
                top,
                &[
                    "merge-base",
                    "--is-ancestor",
                    &self.result.before,
                    remote_main,
                ],
            )
            .is_ok()
        };
        if !includes() {
            self.network(&[
                "fetch",
                "--no-tags",
                "--no-write-fetch-head",
                "--no-recurse-submodules",
                &self.name,
                MAIN,
            ])?;
        }
        if !includes() {
            return Err(self.failed("the result would publish unrelated local history. Its starting commit must be on remote main first"));
        }
        Ok(())
    }

    fn refs(&self) -> Result<(String, Option<String>), Error> {
        let head = format!("refs/heads/{}", self.head);
        let refs = self.network(&["ls-remote", "--refs", &self.name, MAIN, &head])?;
        let tip = |name: &str| {
            refs.lines()
                .filter_map(|line| line.split_once('\t'))
                .find(|(_, branch)| *branch == name)
                .map(|(hash, _)| hash.to_owned())
        };
        let Some(main) = tip(MAIN) else {
            return Err(self
                .failed("the remote has no main branch. Create it first or choose a local merge"));
        };
        let on_remote = tip(&head);
        if on_remote
            .as_ref()
            .is_some_and(|hash| hash != &self.result.tip)
        {
            return Err(self
                .failed("the remote job branch has moved. It will not be overwritten or deleted"));
        }
        Ok((main, on_remote))
    }

    fn find(&self) -> Result<Option<Pull>, Error> {
        let pulls: Vec<Pull> = self.json(&[
            "pr", "list", "--head", &self.head, "--base", "main", "--state", "all", "--json",
            FIELDS,
        ])?;
        let pull = pulls.into_iter().find(|pull| !pull.is_cross_repository);
        if let Some(found) = &pull {
            self.check_pull(found)?;
        }
        Ok(pull)
    }

    // An explicit URL overrides GH_REPO. Only follow pull URLs for the same
    // repository that received the checked commit.
    fn owns_url(&self, url: &str) -> bool {
        let prefix = format!("https://{}/pull/", self.repository).to_ascii_lowercase();
        url.to_ascii_lowercase()
            .strip_prefix(&prefix)
            .is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
    }

    fn check_pull(&self, pull: &Pull) -> Result<(), Error> {
        if pull.is_cross_repository
            || pull.head_ref_oid != self.result.tip
            || pull.base_ref_name != "main"
            || !self.owns_url(&pull.url)
            || !matches!(pull.state.as_str(), "OPEN" | "MERGED")
        {
            return Err(self.failed(
                "the pull request is closed or no longer matches the checked commit and target",
            ));
        }
        Ok(())
    }

    fn view(&self, url: &str) -> Result<Pull, Error> {
        if !self.owns_url(url) {
            return Err(self.failed("gh did not return a pull request URL"));
        }
        let pull: Pull = self.json(&["pr", "view", url, "--json", FIELDS])?;
        self.check_pull(&pull)?;
        Ok(pull)
    }

    fn create(&self) -> Result<Pull, Error> {
        let title = git::git(
            &self.result.top,
            &[
                "log",
                "--reverse",
                "--format=%s",
                &format!("{}..{}", self.result.before, self.result.tip),
                "--",
            ],
        )
        .map_err(|error| self.failed(&error.reason))?;
        let title = title.lines().next().unwrap_or("Validated changes");
        let body = format!(
            "Validated by super-code for job {}. The combined result passed the required command checks.",
            self.job
        );
        let url = self.gh(&[
            "pr", "create", "--base", "main", "--head", &self.head, "--title", title, "--body",
            &body,
        ])?;
        self.view(&url)
    }
}

/// Match gh to the same host and owner as git even in a fork with multiple
/// remotes. Never copy credentials from the URL into a command argument.
fn repository(url: &str) -> Option<String> {
    let (host, path) = match url.split_once("://") {
        Some(("https" | "ssh", address)) => address.split_once('/')?,
        None => url.split_once(':')?,
        _ => return None,
    };
    let host = host.rsplit('@').next()?;
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, repo) = path.split_once('/')?;
    [host, owner, repo]
        .iter()
        .all(|part| {
            !matches!(*part, "" | "." | "..")
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
        })
        .then(|| format!("{host}/{owner}/{repo}"))
}

pub(super) fn deliver(
    place: &JobPlace,
    store: &Store,
    result: &Prepared,
    merge: bool,
) -> Result<(bool, String), Error> {
    let remote = Remote::of(place, result)?;
    let repo: Repository = remote.json(&[
        "repo",
        "view",
        "--json",
        "mergeCommitAllowed,squashMergeAllowed,rebaseMergeAllowed",
    ])?;
    let (main, existing) = remote.refs()?;
    let head = format!("refs/heads/{}", remote.head);
    let target = &remote.repository;
    let sent = format!("{} {target}", remote.head);
    if store
        .clean_steps(&place.job)?
        .iter()
        .any(|s| s.step == "push" && s.detail != sent)
    {
        return Err(remote.failed("the GitHub target changed after a previous push"));
    }
    let mut pull = match remote.find()? {
        Some(pull) => pull,
        None => {
            remote.check_base(&main)?;
            if existing.is_none() {
                let spec = format!("{}:{head}", result.tip);
                remote.network(&[
                    "push",
                    "--no-follow-tags",
                    "--recurse-submodules=no",
                    &remote.name,
                    &spec,
                ])?;
            }
            super::prepare::record(place, store, "push", super::position::PUSH, "pushed", &sent)?;
            remote.create()?
        }
    };
    if merge && pull.state == "OPEN" {
        let strategy = repo
            .strategy()
            .ok_or_else(|| remote.failed("the repository allows no merge strategy"))?;
        remote.gh(&[
            "pr",
            "merge",
            &pull.url,
            strategy,
            "--match-head-commit",
            &result.tip,
        ])?;
        pull = remote.view(&pull.url)?;
        if pull.state != "MERGED" {
            return Err(remote.failed(&format!(
                "{} is still open or queued. Retry pr-merge when checks pass",
                pull.url
            )));
        }
    }
    if pull.state == "MERGED" && remote.refs()?.1.is_some() {
        // Delete only this job's exact SHA, never a newer commit. On a
        // merge queue the branch must stay until the merge is confirmed.
        let lease = format!("--force-with-lease={head}:{}", result.tip);
        remote.network(&[
            "push",
            "--no-follow-tags",
            &lease,
            &remote.name,
            &format!(":{head}"),
        ])?;
    }
    Ok((pull.state == "MERGED", pull.url))
}
