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
use crate::store::Store;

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
    let _lock = place.lock()?;
    let job = &place.job;
    if !place.dir.join(BRIEF_FILE).is_file() {
        return Err(job_error(
            job,
            &format!("it has no {BRIEF_FILE}; the lead writes the confirmed brief first"),
        ));
    }
    let list = place.dir.join(ORCHESTRATORS_FILE);
    let labels = fs::read_to_string(&list)
        .map(|text| labels_of(&text))
        .unwrap_or_default();
    if labels.is_empty() {
        return Err(job_error(
            job,
            &format!(
                "it has no {ORCHESTRATORS_FILE}; run `super-code orchestrators --brief-file {}`",
                place.dir.join(BRIEF_FILE).display()
            ),
        ));
    }
    if !store.packets(job)?.is_empty() {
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
        write_new(&dir.join(JOB_FILE), "")?;
        write_new(&dir.join(VALIDATION_FILE), VALIDATION_SKELETON)?;
        store.add_packet(job, &id, label, &dir.display().to_string())?;
        lines.push(format!(
            "{id}  {}  {}",
            serde_json::Value::from(label.as_str()),
            dir.display()
        ));
    }
    print_to_stdout(&(lines.join("\n") + "\n"))
}

/// Writes a file of a new packet, making its folder.
fn write_new(path: &Path, text: &str) -> Result<(), Error> {
    let io = |source| Error::Io {
        path: path.to_path_buf(),
        source,
    };
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder).map_err(io)?;
    }
    fs::write(path, text).map_err(io)
}
