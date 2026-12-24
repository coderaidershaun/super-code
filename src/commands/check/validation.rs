//! Provides verified copies of the packet checks, to support local recovery so that
//! agents can restore the approved rules without running an edited command.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use super::refused;
use crate::commands::{links, master, run::save_bytes, stdout::print_to_stdout};
use crate::error::Error;
use crate::halt;
use crate::packets::validation::Validation;
use crate::packets::{VALIDATION_FILE, project_of_packet, sha256};
use crate::store::{PacketRecord, Store};

fn expected(packet: &PacketRecord) -> Result<&str, Error> {
    packet.validation_hash.as_deref().ok_or_else(|| {
        refused(format!(
            "packet {} of job {} is not ready. Run `super-code packets ready {}` first",
            packet.id, packet.job, packet.job
        ))
    })
}

pub(in crate::commands) fn confirmed_validation(
    packet: &PacketRecord,
) -> Result<Validation, Error> {
    let hash = expected(packet)?;
    let path = Path::new(&packet.dir).join(VALIDATION_FILE);
    let recovery = format!(
        "run `super-code check restore --packet '{}'`, then retry",
        packet.dir.replace('\'', "'\\''")
    );
    let data = fs::read(&path).map_err(|error| {
        refused(format!(
            "packet-missing: {}: {error}. {recovery}",
            path.display()
        ))
    })?;
    if sha256(&data) != hash {
        return Err(refused(format!(
            "validation-changed: {} differs from the reviewed checks. Preserve edits and {recovery}",
            path.display()
        )));
    }
    let mut validation = parse(&path, &data)?;
    super::repair::apply(packet, &mut validation)?;
    Ok(validation)
}

fn parse(path: &Path, data: &[u8]) -> Result<Validation, Error> {
    serde_yaml_ng::from_slice(data)
        .map_err(|error| refused(format!("cannot parse {}: {error}", path.display())))
}

pub(in crate::commands) fn preserve_validation(dir: &Path, data: &[u8]) -> Result<String, Error> {
    let file = dir.join(VALIDATION_FILE);
    let faults = parse(&file, data)?.faults();
    if !faults.is_empty() {
        return Err(refused(format!(
            "{}: {}",
            file.display(),
            faults.join(". ")
        )));
    }
    preserve(dir, data)
}

fn preserve(dir: &Path, data: &[u8]) -> Result<String, Error> {
    let hash = sha256(data);
    let copy = dir.join(format!("validation-{hash}.yaml"));
    links::check_destination(&project_of_packet(dir).ok_or(Error::NoPacket)?, &copy)?;
    match current_file(&copy)? {
        Some(saved) if saved == data => return Ok(hash),
        Some(_) => return Err(refused(format!("{} has the wrong hash", copy.display()))),
        None => save_bytes(&copy, data)?,
    }
    Ok(hash)
}

fn current_file(path: &Path) -> Result<Option<Vec<u8>>, Error> {
    match fs::read(path) {
        Ok(data) => Ok(Some(data)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(source) => Err(Error::Io {
            path: path.to_owned(),
            source,
        }),
    }
}

fn require_owner(store: &Store, packet: &PacketRecord) -> Result<(), Error> {
    master::allow_job(store, &packet.job)?;
    if std::env::var_os(halt::RUN_VARIABLE).is_some()
        && !master::caller_leads(store, &packet.job)?
        && (packet.run_id.is_none() || packet.run_id != halt::calling_run())
    {
        return Err(refused(
            "only the lead or packet owner can restore validation".into(),
        ));
    }
    Ok(())
}

pub(super) fn restore(store: &Store, packet: &PacketRecord) -> Result<(), Error> {
    require_owner(store, packet)?;
    let dir = Path::new(&packet.dir);
    let path = dir.join(VALIDATION_FILE);
    let project = project_of_packet(dir).ok_or(Error::NoPacket)?;
    links::check_destination(&project, &path)?;
    let _lock = packet.lock_current(store)?;
    let hash = expected(packet)?;
    let copy = dir.join(format!("validation-{hash}.yaml"));
    links::check_destination(&project, &copy)?;
    let original = current_file(&path)?;
    if let Some(data) = &original
        && sha256(data) == hash
    {
        // A job confirmed by an older binary may not have a saved copy yet.
        preserve(dir, data)?;
        return print_to_stdout(&format!("{} already matches {hash}\n", path.display()));
    }
    let bytes = fs::read(&copy).map_err(|error| {
        refused(format!(
            "cannot restore {} from {}: {error}. Restore the original file with SHA-256 {hash}",
            path.display(),
            copy.display()
        ))
    })?;
    if sha256(&bytes) != hash {
        return Err(refused(format!(
            "{} does not match the confirmed hash",
            copy.display()
        )));
    }
    // A changed file may contain someone's work. Keep it even if the next write fails.
    let kept = match &original {
        Some(current) => format!(
            ". Previous content saved in validation-{}.yaml",
            preserve(dir, current)?
        ),
        None => String::new(),
    };
    if current_file(&path)? != original {
        return Err(refused(format!(
            "{} changed while restoring. Retry",
            path.display()
        )));
    }
    save_bytes(&path, &bytes)?;
    print_to_stdout(&format!(
        "restored {} from hash {hash}{kept}\n",
        path.display()
    ))
}
