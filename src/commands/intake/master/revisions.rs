//! Provides saved corrections before approval, to support interrupted planning
//! so that a new lead receives every request still awaiting a review screen.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::commands::packets::job_error;
use crate::commands::run::{PLAN, read_record, require_idle, save_record};
use crate::error::Error;
use crate::store::Store;

#[derive(Deserialize, Serialize)]
struct Pending {
    launch: String,
    instructions: Vec<String>,
}

fn path(dir: &Path) -> PathBuf {
    dir.join(PLAN).join("revisions.json")
}

fn read(dir: &Path) -> Result<Option<Pending>, Error> {
    let file = path(dir);
    crate::commands::links::check_destination(dir, &file)?;
    read_record(&file)
}

/// A poll only needs to know whether a review is outstanding.
pub(super) fn outstanding(dir: &Path) -> bool {
    path(dir).try_exists().unwrap_or(true)
}

pub(super) fn instructions(dir: &Path) -> Result<Vec<String>, Error> {
    Ok(read(dir)?.map(|r| r.instructions).unwrap_or_default())
}

/// Called with both the job and plan locks held. Publish the correction
/// before replacing the checkpoint. If interrupted between the two writes,
/// the older launcher must not claim the new instructions.
pub(super) fn prepare(
    dir: &Path,
    launch: &str,
    instruction: Option<&str>,
    prompt: &mut String,
) -> Result<(), Error> {
    let mut instructions = instructions(dir)?;
    if let Some(text) = instruction
        && instructions.last().is_none_or(|last| last != text)
    {
        instructions.push(text.to_owned());
    }
    if instructions.is_empty() {
        return Ok(());
    }
    prompt.push_str("\nPending revisions from the person, oldest first. Preserve any edits already made. Update the affected inputs and rerun `super-code packets ready`. These requests do not approve a build.\n");
    for text in &instructions {
        prompt.push_str(text);
        prompt.push_str("\n\n");
    }
    save_record(
        &path(dir),
        &Pending {
            launch: launch.to_owned(),
            instructions,
        },
    )
}

pub(in crate::commands) fn matches_launch(dir: &Path, launch: Option<&str>) -> Result<bool, Error> {
    Ok(read(dir)?.is_none_or(|saved| Some(saved.launch.as_str()) == launch))
}

/// The caller holds the job lock. Only an admitted lead can present the
/// revised inputs. A host reprinting the old files must not clear a revision.
pub(in crate::commands) fn before_review(
    store: &Store,
    job: &str,
    dir: &Path,
    confirming: bool,
) -> Result<bool, Error> {
    let Some(master) = store.master_for_job(job)? else {
        return Ok(false);
    };
    super::allow_job(store, job)?;
    if !store
        .job(job)?
        .is_some_and(|record| Path::new(&record.dir) == dir)
    {
        return Err(job_error(job, "return to the checkout that owns this job"));
    }
    let pending = read(dir)?.is_some();
    if pending && (confirming || !super::caller_leads(store, job)?) {
        return Err(job_error(
            job,
            &format!(
                "a revision is pending. Wait for the code-lead's new review screen or resume it with `super-code master launch {master} --retry {job}`"
            ),
        ));
    }
    if confirming {
        require_idle(store, job)?;
    }
    Ok(pending)
}

pub(in crate::commands) fn reviewed(dir: &Path) -> Result<(), Error> {
    let path = path(dir);
    std::fs::remove_file(&path).map_err(|source| Error::Io { path, source })
}
