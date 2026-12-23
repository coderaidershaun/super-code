//! Provides master records, to support a change of host session so that the
//! original request, assignments and stop switch survive the session.

use super::rows::Row;
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Master {
    pub id: i64,
    pub request: String,
    pub config: String,
    pub root: String,
    pub stopped: bool,
    /// A stop invalidates commands spawned before the next resume.
    #[serde(skip)]
    pub(crate) generation: i64,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Assignment {
    pub master: i64,
    pub label: String,
    pub request: String,
    pub config: String,
}

#[derive(Debug)]
pub struct MasterMember {
    pub master: i64,
    pub label: String,
    pub job: String,
    pub stopped: bool,
}

pub(super) fn master<R: Row>(row: &R) -> Result<Master, R::Error> {
    Ok(Master {
        id: row.column("id")?,
        request: row.column("request")?,
        config: row.column("config")?,
        root: row.column("root")?,
        stopped: row.column("stopped")?,
        generation: row.column("generation")?,
    })
}

pub(super) fn assignment<R: Row>(row: &R) -> Result<(String, Assignment), R::Error> {
    Ok((
        row.column("job")?,
        Assignment {
            master: row.column("master")?,
            label: row.column("label")?,
            request: row.column("request")?,
            config: row.column("config")?,
        },
    ))
}

pub(super) fn member<R: Row>(row: &R) -> Result<MasterMember, R::Error> {
    Ok(MasterMember {
        master: row.column("master")?,
        job: row.column("job")?,
        label: row.column("label")?,
        stopped: row.column("stopped")?,
    })
}

pub(super) fn stopped(master: i64) -> crate::error::Error {
    crate::error::Error::CheckRefused {
        reason: format!(
            "master {master} has stopped. Inspect it with `super-code master status {master}`"
        ),
    }
}

pub(super) fn check_stop(id: i64, changed: bool) -> Result<(), crate::error::Error> {
    if changed {
        return Ok(());
    }
    Err(crate::error::Error::CheckRefused {
        reason: format!(
            "master {id} is still stopping or its hold changed. Inspect `super-code master status {id}` before trying again"
        ),
    })
}
