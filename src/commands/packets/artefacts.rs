//! Provides a receipt for each temporary worktree, to support safe cleanup
//! so that a name or folder shared with someone else's branch proves nothing.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::merge::worktree_failed;
use super::{JobPlace, job_error};
use crate::error::Error;
use crate::packets::git;
use crate::packets::newfiles::is_never;
use crate::store::{PacketRecord, Store};

/// The branch and directory we actually created, with the last tip safely
/// accounted for. Keep this in the job folder, outside a worker's checkout.
#[derive(Deserialize, Serialize)]
struct Receipt {
    path: PathBuf,
    tip: String,
}

fn io(path: &Path) -> impl Fn(std::io::Error) -> Error + '_ {
    move |source| Error::Io {
        path: path.to_owned(),
        source,
    }
}

fn file(folder: &Path, name: &str) -> PathBuf {
    folder.join("worktrees").join(name)
}

fn writer_of(packet: &str, name: &str) -> bool {
    name.strip_prefix(packet)
        .and_then(|tail| tail.strip_prefix("-w"))
        .is_some_and(|number| !number.is_empty() && number.bytes().all(|c| c.is_ascii_digit()))
}

fn is_worktree(name: &str, packets: &[PacketRecord]) -> bool {
    name == "merged"
        || packets
            .iter()
            .any(|packet| packet.id == name || writer_of(&packet.id, name))
}

/// Keep the job's worktrees private to their respective packets. An
/// absolute --cwd or a symlink must not let another packet replace edits.
pub(in crate::commands) fn require_writer(
    packet: &PacketRecord,
    packets: &[PacketRecord],
    cwd: &Path,
) -> Result<(), Error> {
    let Some(folder) = Path::new(&packet.dir).parent() else {
        return Err(Error::NoPacket);
    };
    let dir = folder.join("worktrees");
    if !dir.try_exists().map_err(io(&dir))? {
        return Ok(());
    }
    for entry in fs::read_dir(&dir).map_err(io(&dir))? {
        let entry = entry.map_err(io(&dir))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let branch = name.strip_suffix(".creating").unwrap_or(&name);
        if name == packet.id || writer_of(&packet.id, &name) || !is_worktree(branch, packets) {
            continue;
        }
        let receipt = read(&entry.path())?;
        if cwd.starts_with(&receipt.path) || receipt.path.starts_with(cwd) {
            let owner = branch.split_once("-w").map_or(branch, |(owner, _)| owner);
            return Err(Error::CheckRefused {
                reason: format!(
                    "{} belongs to packet {owner}. Use this packet's checkout or `super-code tree new`",
                    receipt.path.display()
                ),
            });
        }
    }
    Ok(())
}

fn remember(folder: &Path, name: &str, tree: &Path, tip: &str) -> Result<(), Error> {
    let path = file(folder, name);
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let receipt = Receipt {
        path: fs::canonicalize(tree).map_err(io(tree))?,
        tip: tip.to_owned(),
    };
    let bytes =
        serde_json::to_vec(&receipt).map_err(|error| io(&path)(std::io::Error::other(error)))?;
    fs::write(&temp, bytes).map_err(io(&temp))?;
    fs::rename(&temp, &path).map_err(io(&path))
}

fn read(path: &Path) -> Result<Receipt, Error> {
    let data = fs::read(path).map_err(io(path))?;
    serde_json::from_slice(&data).map_err(|error| io(path)(std::io::Error::other(error)))
}

/// Create a branch once. A retry may reuse only the exact checkout we made.
pub(in crate::commands) fn open(
    place: &JobPlace,
    store: &Store,
    top: &Path,
    tree: &Path,
    name: &str,
    base: &str,
) -> Result<(), Error> {
    let dir = place.dir.join("worktrees");
    fs::create_dir_all(&dir).map_err(io(&dir))?;
    let receipt = file(&place.dir, name);
    if receipt.try_exists().map_err(io(&receipt))? {
        return require(place, top, tree, name);
    }
    let branch = format!("super-code/{}/{name}", place.job);
    // Git creates the branch and checkout in a subprocess. Reserve only
    // an empty location and a new branch. If the launcher dies before
    // collecting the result, the next launch can verify both against it.
    let pending_name = format!("{name}.creating");
    let pending = file(&place.dir, &pending_name);
    fs::create_dir_all(tree).map_err(io(tree))?;
    if !pending.try_exists().map_err(io(&pending))? {
        let branch_ref = format!("refs/heads/{branch}");
        if fs::symlink_metadata(tree).map_err(io(tree))?.is_symlink()
            || fs::read_dir(tree)
                .map_err(io(tree))?
                .next()
                .transpose()
                .map_err(io(tree))?
                .is_some()
            || git::git(top, &["rev-parse", "--verify", "-q", &branch_ref]).is_ok()
        {
            return Err(job_error(
                &place.job,
                &format!("the worktree or branch {branch} already exists without a receipt"),
            ));
        }
        remember(&place.dir, &pending_name, tree, base)?;
    }
    let reserved = read(&pending)?;
    if reserved.tip != base || fs::canonicalize(tree).map_err(io(tree))? != reserved.path {
        return Err(job_error(
            &place.job,
            "the pending checkout has a different base or location",
        ));
    }
    if !tree.join(".git").try_exists().map_err(io(tree))? {
        git::add_worktree(top, tree, &branch, base)
            .map_err(|error| worktree_failed(store, &error))?;
    }
    require_checkout(place, top, tree, name, &reserved)?;
    let tip =
        git::git(tree, &["rev-parse", "HEAD"]).map_err(|error| worktree_failed(store, &error))?;
    if tip != base {
        return Err(job_error(
            &place.job,
            "the pending checkout moved from the job's base",
        ));
    }
    fs::rename(&pending, &receipt).map_err(io(&receipt))
}

/// Refuse an unrelated repository, a moved worktree or a branch switched
/// since creation, even if the path appears to be under the job's folder.
pub(in crate::commands) fn require(
    place: &JobPlace,
    top: &Path,
    tree: &Path,
    name: &str,
) -> Result<(), Error> {
    let stored = read(&file(&place.dir, name))?;
    require_checkout(place, top, tree, name, &stored)
}

fn require_checkout(
    place: &JobPlace,
    top: &Path,
    tree: &Path,
    name: &str,
    stored: &Receipt,
) -> Result<(), Error> {
    let branch = format!("refs/heads/super-code/{}/{name}", place.job);
    let common = |dir: &Path| {
        git::git(
            dir,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .ok()
    };
    let same = fs::canonicalize(tree).is_ok_and(|path| path == stored.path)
        && git::top(tree).is_ok_and(|root| root == stored.path)
        && common(tree).is_some_and(|root| Some(root) == common(top))
        && git::git(tree, &["symbolic-ref", "-q", "HEAD"])
            .ok()
            .as_ref()
            == Some(&branch);
    if !same {
        return Err(job_error(
            &place.job,
            &format!(
                "{} is no longer the job's worktree on {branch}",
                tree.display()
            ),
        ));
    }
    Ok(())
}

/// Preserve any subsequent work by remembering exactly which revision was
/// incorporated into the next branch.
pub(in crate::commands) fn included(
    place: &JobPlace,
    store: &Store,
    top: &Path,
    tree: &Path,
    name: &str,
) -> Result<(), Error> {
    require(place, top, tree, name)?;
    let tip =
        git::git(tree, &["rev-parse", "HEAD"]).map_err(|error| worktree_failed(store, &error))?;
    remember(&place.dir, name, tree, &tip)
}

/// Validate every checkout before removing any. Modified or unmerged work
/// stays available for recovery. Only declared build output can be discarded.
fn check(
    place: &JobPlace,
    store: &Store,
    top: &Path,
    name: &str,
    receipt: &Receipt,
    force: bool,
    never: &[String],
) -> Result<Option<String>, Error> {
    let branch = format!("refs/heads/super-code/{}/{name}", place.job);
    let tip = git::git(top, &["rev-parse", "--verify", "-q", &branch]).ok();
    let path = &receipt.path;
    let changed = || {
        job_error(
            &place.job,
            &format!(
                "new work on {branch} has not been integrated. It is safe in {}. Save it before retrying cleanup",
                path.display()
            ),
        )
    };
    if !force && tip.as_deref().is_some_and(|tip| tip != receipt.tip) {
        return Err(changed());
    }
    if path.exists() {
        require(place, top, path, name)?;
        let others = git::git(path, &["ls-files", "--others", "--exclude-standard", "-z"])
            .map_err(|error| worktree_failed(store, &error))?;
        if !force
            && (git::git(path, &["diff", "--quiet"]).is_err()
                || git::git(path, &["diff", "--cached", "--quiet"]).is_err()
                || others
                    .split_terminator('\0')
                    .any(|file| !is_never(file, never)))
        {
            return Err(changed());
        }
    } else if tip.is_some() {
        // A worktree moved by the user may still have this branch checked
        // out. Never remove the ref beneath the moved checkout.
        let listed = git::git(top, &["worktree", "list", "--porcelain"])
            .map_err(|error| worktree_failed(store, &error))?;
        if listed
            .lines()
            .any(|line| line.strip_prefix("branch ") == Some(&branch))
        {
            return Err(job_error(
                &place.job,
                &format!("the worktree for {branch} moved or is missing. Its branch was kept"),
            ));
        }
    }
    Ok(tip)
}

/// Catch forgotten parallel changes while the orchestrator can still merge
/// them and repeat its checks. An idle writer needs no merge.
pub(in crate::commands) fn writers_done(store: &Store, packet: &PacketRecord) -> Result<(), Error> {
    let Some(tree) = packet.tree.as_deref().map(Path::new) else {
        return Ok(());
    };
    let project =
        crate::packets::project_of_packet(Path::new(&packet.dir)).ok_or(Error::NoPacket)?;
    let place = JobPlace::of(&project, &packet.job)?;
    let dir = place.dir.join("worktrees");
    if !dir.is_dir() {
        return Ok(());
    }
    let top = git::top(&project).map_err(|error| worktree_failed(store, &error))?;
    let never = crate::config::orchestration::never_of(&project);
    for entry in fs::read_dir(&dir).map_err(io(&dir))? {
        let entry = entry.map_err(io(&dir))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !writer_of(&packet.id, &name) {
            continue;
        }
        let mut receipt = read(&entry.path())?;
        let path = &receipt.path;
        require(&place, &top, path, &name)?;
        // A manually resolved tree merge can have completed since the CLI
        // last saw the writer.
        let tip = git::git(path, &["rev-parse", "HEAD"])
            .map_err(|error| worktree_failed(store, &error))?;
        if tip != receipt.tip && git::is_merged(tree, &tip) {
            receipt.tip = tip;
            remember(&place.dir, &name, path, &receipt.tip)?;
        }
        match check(&place, store, &top, &name, &receipt, false, &never) {
            Err(Error::Job { .. }) => {
                return Err(job_error(
                    &place.job,
                    &format!(
                        "writer {name} has work to merge. Run `super-code tree merge {:?}`, then repeat the checks",
                        path.display().to_string()
                    ),
                ));
            }
            Err(error) => return Err(error),
            Ok(_) => {}
        }
    }
    Ok(())
}

/// Remove only specifically excluded output before Git's own last check for
/// new changes. Never force removal for a normal delivery.
fn discard_cache(tree: &Path, never: &[String]) -> Result<(), git::GitError> {
    let others = git::git(tree, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    let paths: Vec<_> = others
        .split_terminator('\0')
        .filter(|file| is_never(file, never))
        .collect();
    for files in paths.chunks(100) {
        let mut clean = vec!["--literal-pathspecs", "clean", "-q", "-f", "--"];
        clean.extend(files);
        git::git(tree, &clean)?;
    }
    Ok(())
}

/// Remove recorded worktrees and branches in order, with the merged copy
/// last, so interrupted cleanup remains resumable. Never prune other jobs.
pub(super) fn remove(
    place: &JobPlace,
    store: &Store,
    top: &Path,
    force: bool,
) -> Result<(usize, usize), Error> {
    let failed = |error| worktree_failed(store, &error);
    let job = &place.job;
    if store.job(job)?.is_some_and(|job| job.status == "removed")
        || store
            .clean_steps(job)?
            .iter()
            .any(|step| step.step == "remove" && step.status == "removed")
    {
        return Ok((0, 0));
    }
    let dir = place.dir.join("worktrees");
    let never = crate::config::orchestration::never_of(&place.project);
    let mut trees = Vec::new();
    let packets = store.packets(job)?;
    let receipts = fs::read_dir(&dir).map_err(io(&dir))?;
    for entry in receipts {
        let entry = entry.map_err(io(&dir))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_worktree(&name, &packets) {
            continue;
        }
        let receipt = read(&entry.path())?;
        let tip = check(place, store, top, &name, &receipt, force, &never)?;
        trees.push((name, receipt, tip));
    }
    trees.sort_by_key(|(name, _, _)| name == "merged");
    let (mut removed, mut deleted) = (0, 0);
    for (name, receipt, tip) in trees {
        let branch = format!("refs/heads/super-code/{job}/{name}");
        if receipt.path.exists() {
            let path = receipt.path.display().to_string();
            require(place, top, &receipt.path, &name)?;
            if force {
                git::git(top, &["worktree", "remove", "--force", &path]).map_err(failed)?;
            } else {
                discard_cache(&receipt.path, &never).map_err(failed)?;
                git::git(top, &["worktree", "remove", &path]).map_err(failed)?;
            }
            removed += 1;
        }
        if let Some(tip) = tip {
            git::git(top, &["update-ref", "-d", &branch, &tip]).map_err(failed)?;
            deleted += 1;
        }
        if let Some(folder) = receipt.path.parent() {
            // Nonempty directories can contain files we didn't create.
            let _ = fs::remove_dir(folder);
            if std::env::var_os("SUPER_CODE_TREES").is_none_or(|root| root.is_empty())
                && folder.parent() == Some(git::trees_root(top).as_path())
            {
                let _ = fs::remove_dir(git::trees_root(top));
            }
        }
    }
    if let Some(base) = store.job(job)?.and_then(|job| job.base) {
        let base_ref = format!("refs/super-code/{job}/base");
        if git::git(top, &["rev-parse", "--verify", "-q", &base_ref]).is_ok() {
            git::git(top, &["update-ref", "-d", &base_ref, &base]).map_err(failed)?;
        }
    }
    Ok((removed, deleted))
}
