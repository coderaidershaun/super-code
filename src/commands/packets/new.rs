//! Provides `super-code packets new`, one packet folder for each orchestrator of a
//! job, to support the lead writing each orchestrator's job and validation so that
//! every packet starts from the same format and rules.

use std::fs;
use std::path::Path;

use super::super::stdout::print_to_stdout;
use super::{JobPlace, job_error};
use crate::error::Error;
use crate::packets::{
    BRIEF_FILE, JOB_FILE, ORCHESTRATORS_FILE, VALIDATION_FILE, VALIDATION_SKELETON, labels_of,
};
use crate::store::{PacketRecord, Store};

/// The fixed text to the lead; the list of packets follows it.
const AUTHORING: &str = "\
Write one packet for each orchestrator, in its folder below.
- job.md: the clear prompt for the part of the brief that this orchestrator owns.
- validation.yaml: what correct output of that part looks like, by the agent-prompt-validation skill; its format, its place and its rules are those in the comments of the file, not the skill's.
Then run `super-code packets ready <job>`. Show its output to the person, unchanged, and run the line it ends with; only when it ends with a choice, ask the person that choice, as options to pick from.";

/// # Errors
/// [`Error::Job`] when the brief or the list of orchestrators is missing or the
/// packets exist already, and the errors of the files and the store.
pub(super) fn run(place: &JobPlace, store: &Store) -> Result<(), Error> {
    let _lock = place.lock_work(store)?;
    let job = &place.job;
    if !place.dir.join(BRIEF_FILE).is_file() {
        return Err(job_error(
            job,
            &format!("it has no {BRIEF_FILE}; the lead writes the confirmed brief first"),
        ));
    }
    let existing = store.packets(job)?;
    let labels = plan(place, &existing)?;
    if existing.len() == labels.len()
        || existing.iter().any(|packet| packet.status != "written")
        || store
            .job(job)?
            .is_some_and(|record| record.status != "written")
    {
        return Err(job_error(
            job,
            "its packets exist already; edit them, then run `super-code packets ready`",
        ));
    }

    store.ensure_job(job, &place.dir.display().to_string())?;
    let mut lines = vec![AUTHORING.replace("<job>", job)];
    for (index, label) in labels.iter().enumerate() {
        let id = format!("o{}", index + 1);
        let dir = place.dir.join(&id);
        if index >= existing.len() {
            crate::commands::links::check_destination(&place.project, &dir)?;
            write_new(&dir.join(JOB_FILE), "")?;
            write_new(&dir.join(VALIDATION_FILE), VALIDATION_SKELETON)?;
            store.add_packet(job, &id, label, &dir.display().to_string())?;
        }
        lines.push(format!(
            "{id}  {}  {}",
            serde_json::Value::from(label.as_str()),
            dir.display()
        ));
    }
    print_to_stdout(&(lines.join("\n") + "\n"))
}

/// A crash can leave only the first few rows. Never launch that prefix as
/// the whole request, or change an assignment that already has files.
pub(super) fn plan(place: &JobPlace, packets: &[PacketRecord]) -> Result<Vec<String>, Error> {
    let list = place.dir.join(ORCHESTRATORS_FILE);
    let labels = match fs::read_to_string(&list) {
        Ok(text) => labels_of(&text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(source) => return Err(Error::Io { path: list, source }),
    };
    if labels.is_empty() {
        return Err(job_error(
            &place.job,
            &format!(
                "it has no {ORCHESTRATORS_FILE}; run `super-code orchestrators --brief-file {}`",
                place.dir.join(BRIEF_FILE).display()
            ),
        ));
    }
    for (index, packet) in packets.iter().enumerate() {
        if labels.get(index) != Some(&packet.label)
            || packet.id != format!("o{}", index + 1)
            || place.dir.join(&packet.id) != Path::new(&packet.dir)
        {
            return Err(job_error(
                &place.job,
                "the planned orchestrators changed. Restore the original list and packet folders",
            ));
        }
    }
    Ok(labels)
}

pub(super) fn require_complete(place: &JobPlace, packets: &[PacketRecord]) -> Result<(), Error> {
    if plan(place, packets)?.len() != packets.len() {
        return Err(job_error(
            &place.job,
            &format!(
                "packet creation was interrupted. Run `super-code packets new {}` to fill the missing packets",
                place.job
            ),
        ));
    }
    Ok(())
}

fn write_new(path: &Path, text: &str) -> Result<(), Error> {
    let io = |source| Error::Io {
        path: path.to_path_buf(),
        source,
    };
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder).map_err(io)?;
    }
    if crate::commands::links::is_symlink(path) {
        return Err(Error::SymbolicLink {
            path: path.to_owned(),
        });
    }
    if !path.is_file() {
        crate::commands::run::save_bytes(path, text.as_bytes())?;
    }
    Ok(())
}
