//! Provides a common run store, to support monitoring and recovery so that SQLite and
//! PostgreSQL expose the same job and session records.

mod lost;
pub mod place;
mod postgres;
mod records;
mod repo;
mod rows;
mod sqlite;

use std::path::Path;
use std::time::Duration;

use crate::error::Error;
use crate::vendors::event::{Outcome, Status, Stream, Usage};

use self::place::Kept;
use self::postgres::Postgres;
use self::sqlite::Sqlite;

pub use self::place::Place;
pub use self::postgres::Endpoint;
pub use self::sqlite::DATABASE_FILE;

pub use self::records::{
    CheckRecord, CleanStep, FieldValue, JobField, JobRecord, Message, NewCheck, NewCleanStep,
    NewRun, OpenHalt, PacketField, PacketRecord, RawLine, RunRecord, Session, StepUp, millis_of,
    now_utc, wall_ms,
};

/// The back end that holds the records: the only thing a [`Store`] chooses.
enum Backend {
    Sqlite(Sqlite),
    Postgres(Box<Postgres>),
}

/// The project the records belong to, as the records name it.
#[derive(Clone, Debug)]
pub struct Project {
    pub id: String,
    /// The repository as the world knows it, such as `owner/name`.
    pub repo: String,
    pub host: String,
}

/// One project's records, in whichever back end its place names.
pub struct Store {
    backend: Backend,
    place: Place,
    project: Project,
    /// Where the records are, for a person: the file, or the database
    /// without its password.
    shown: String,
}

/// The store's interface, one line per operation: each is a method of
/// [`Store`] that the back end in use answers. Both back ends must have every
/// one with this signature, or the crate does not build.
macro_rules! operations {
    ($( $(#[$doc:meta])* fn $name:ident(&self $(, $arg:ident: $ty:ty)*) -> $ret:ty; )*) => {
        impl Store {
            $(
                $(#[$doc])*
                ///
                /// # Errors
                /// The errors of the store.
                pub fn $name(&self $(, $arg: $ty)*) -> $ret {
                    match &self.backend {
                        Backend::Sqlite(records) => records.$name($($arg),*),
                        Backend::Postgres(records) => records.$name($($arg),*),
                    }
                }
            )*
        }
    };
}

operations! {
    /// Lists every run of one job, including ended runs without a session id.
    fn sessions(&self, job: &str) -> Result<Vec<Session>, Error>;
    /// Queues a note only if the target is still running.
    fn send_message(&self, recipient: i64, sender: Option<i64>, body: &str) -> Result<Option<i64>, Error>;
    /// Reads the messages addressed to a run in send order.
    fn messages(&self, recipient: i64, all: bool) -> Result<Vec<Message>, Error>;
    /// Acknowledges a message the recipient has printed.
    fn acknowledge(&self, recipient: i64, id: i64) -> Result<(), Error>;
    /// Appends one normalised event, already encoded as a JSON line.
    fn add_event(&self, run: i64, body: &str) -> Result<(), Error>;
    /// Appends one line exactly as the vendor wrote it.
    fn add_raw_line(&self, run: i64, stream: Stream, line: &str) -> Result<(), Error>;
    /// Saves the session id and model as soon as the vendor tells them, so a
    /// run that is killed later can still be resumed.
    fn note_session(&self, run: i64, outcome: &Outcome) -> Result<(), Error>;
    /// Closes a run's row with how it ended.
    fn finish_run(&self, run: i64, status: Status, exit_code: Option<i32>, duration: Duration, outcome: &Outcome) -> Result<(), Error>;
    /// Marks a run that stopped at `seconds` since 1970 as killed, if it is still running.
    fn kill_lost_run(&self, run: i64, seconds: f64) -> Result<(), Error>;
    /// Adds the token counts of one model call to a run while it goes.
    fn note_turns(&self, run: i64, usage: &Usage) -> Result<(), Error>;
    /// Records the skill files a run's agent named.
    fn note_skills_read(&self, run: i64, files: &[String]) -> Result<(), Error>;
    /// Marks a running row killed once both the recorder and vendor are gone.
    fn close_abandoned_runs(&self) -> Result<(), Error>;
    /// The newest runs first, at most `limit`, only those of `status` when given.
    fn runs(&self, status: Option<&str>, limit: u32) -> Result<Vec<RunRecord>, Error>;
    /// Every run recorded for packet `packet` of job `job`, oldest first.
    fn runs_of_packet(&self, job: &str, packet: &str) -> Result<Vec<RunRecord>, Error>;
    /// The events of `run` after sequence number `after`, each with its number.
    fn events_after(&self, run: i64, after: i64) -> Result<Vec<(i64, String)>, Error>;
    /// Every line the vendor wrote during `run`, in order.
    fn raw_lines(&self, run: i64) -> Result<Vec<RawLine>, Error>;
    /// Records a halt and returns its id.
    fn raise_halt(&self, code: &str, message: &str, run: Option<i64>) -> Result<i64, Error>;
    /// The halts not yet cleared, oldest first; with `all`, every halt.
    fn halts(&self, all: bool) -> Result<Vec<OpenHalt>, Error>;
    /// The oldest halt not yet cleared, if any.
    fn open_halt(&self) -> Result<Option<OpenHalt>, Error>;
    /// Clears a halt; false when there is no open halt with that id.
    fn clear_halt(&self, id: i64) -> Result<bool, Error>;
    /// Records a step of a clean-up, in place of an earlier record of the same step.
    fn set_clean_step(&self, step: &NewCleanStep<'_>) -> Result<(), Error>;
    /// The recorded steps of a job's clean-up, in order.
    fn clean_steps(&self, job: &str) -> Result<Vec<CleanStep>, Error>;
    /// Keeps a policy's text once, under its sha256.
    fn keep_policy(&self, hash: &str, text: &str) -> Result<(), Error>;
    /// Records a job unless it is recorded already.
    fn ensure_job(&self, id: &str, dir: &str) -> Result<(), Error>;
    /// The job with this id, if recorded.
    fn job(&self, id: &str) -> Result<Option<JobRecord>, Error>;
    /// Every job, oldest first.
    fn jobs(&self) -> Result<Vec<JobRecord>, Error>;
    /// Sets one field of a job.
    fn set_job(&self, id: &str, field: JobField, value: &dyn FieldValue) -> Result<(), Error>;
    /// Records the validated commit of a job.
    fn set_validated_commit(&self, job: &str, hash: &str, branch: &str) -> Result<(), Error>;
    /// The validated commit of a job, if made.
    fn validated_commit(&self, job: &str) -> Result<Option<String>, Error>;
    /// Records a person's confirmation of a job.
    fn confirm_job(&self, id: &str, hash: &str, said: &str) -> Result<(), Error>;
    /// Records a packet of a job.
    fn add_packet(&self, job: &str, id: &str, label: &str, dir: &str) -> Result<(), Error>;
    /// The packets of a job, in order.
    fn packets(&self, job: &str) -> Result<Vec<PacketRecord>, Error>;
    /// The packet whose folder is `dir`, if any.
    fn packet_by_dir(&self, dir: &str) -> Result<Option<PacketRecord>, Error>;
    /// Sets one field of a packet.
    fn set_packet(&self, job: &str, id: &str, field: PacketField, value: &dyn FieldValue) -> Result<(), Error>;
    /// Records the fit of a packet and the hash of the job it was fitted to.
    fn set_packet_fit(&self, job: &str, id: &str, hash: &str, fit: &serde_json::Value) -> Result<(), Error>;
    /// Records a person's confirmation of a packet's validation.
    fn confirm_packet(&self, job: &str, id: &str, validation_hash: &str) -> Result<(), Error>;
    /// Records one result of one check and returns its id.
    fn add_check(&self, check: &NewCheck<'_>) -> Result<i64, Error>;
    /// Marks a check result as the end of counted round `round`.
    fn mark_counted(&self, record: i64, round: i64, tree_hash: Option<&str>) -> Result<(), Error>;
    /// Why the packet whose folder is `dir` must stop, if it must.
    fn packet_stop(&self, dir: &str, grace_s: u64) -> Result<Option<String>, Error>;
    /// Records a step-up told to a packet's orchestrator at `round`, for `check_id`:
    /// the rung of the policy's ladder super-code named.
    fn add_step_up(&self, job: &str, packet: &str, round: i64, check_id: &str, rung: i64) -> Result<(), Error>;
    /// Gives the oldest step-up of a packet not yet taken to `run`; false when none waits.
    fn take_step_up(&self, job: &str, packet: &str, run: i64) -> Result<bool, Error>;
    /// The step-ups of a packet, oldest first.
    fn step_ups(&self, job: &str, packet: &str) -> Result<Vec<StepUp>, Error>;
    /// Every result of the checks of a packet, oldest first.
    fn checks(&self, job: &str, packet: &str) -> Result<Vec<CheckRecord>, Error>;
}

impl Store {
    /// The most recent runs, without prompts and with truncated final messages.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn newest_runs_in_brief(&self, limit: u32) -> Result<Vec<RunRecord>, Error> {
        self.runs_in_brief(limit, false)
    }

    /// Watch also needs every running agent and the chain of parents that
    /// connects it to the job, even if they predate the recent history.
    pub(crate) fn runs_in_brief(
        &self,
        limit: u32,
        include_live: bool,
    ) -> Result<Vec<RunRecord>, Error> {
        match &self.backend {
            Backend::Sqlite(records) => records.runs_in_brief(limit, include_live),
            Backend::Postgres(records) => records.runs_in_brief(limit, include_live),
        }
    }

    /// Records a standalone run and returns its number in this project.
    ///
    /// # Errors
    /// The errors of the store, or a refusal if the session is already active.
    pub fn start_run(&self, run: &NewRun<'_>) -> Result<i64, Error> {
        self.register_run(run, None)
    }

    /// Claim a new job before fitting its request. Two workspaces sharing
    /// a store must not reuse a number or replace the original host session.
    pub(crate) fn claim_job(
        &self,
        id: &str,
        dir: &str,
        lead: &serde_json::Value,
    ) -> Result<bool, Error> {
        match &self.backend {
            Backend::Sqlite(records) => records.claim_job(id, dir, lead),
            Backend::Postgres(records) => records.claim_job(id, dir, lead),
        }
    }

    /// Publish the owner and its checkout in the same transaction as the
    /// run. No vendor process can start before this transaction commits.
    pub(crate) fn register_run(
        &self,
        run: &NewRun<'_>,
        owner: Option<&PacketRecord>,
    ) -> Result<i64, Error> {
        match &self.backend {
            Backend::Sqlite(records) => records.register_run(run, owner),
            Backend::Postgres(records) => records.register_run(run, owner),
        }
    }

    /// Even a hard kill of the recorder need not end the vendor. Remember
    /// the process to avoid admitting another writer into its checkout.
    pub(crate) fn note_vendor(&self, run: i64, pid: u32) -> Result<(), Error> {
        match &self.backend {
            Backend::Sqlite(records) => records.note_vendor(run, i64::from(pid)),
            Backend::Postgres(records) => records.note_vendor(run, i64::from(pid)),
        }
    }

    /// A waiter may only settle the attempt it actually inspected.
    pub(crate) fn transition_packet(
        &self,
        packet: &PacketRecord,
        next: &str,
    ) -> Result<bool, Error> {
        match &self.backend {
            Backend::Sqlite(records) => records.transition_packet(packet, next),
            Backend::Postgres(records) => records.transition_packet(packet, next),
        }
    }

    pub(crate) fn transition_job(
        &self,
        job: &str,
        previous: &str,
        next: &str,
    ) -> Result<bool, Error> {
        match &self.backend {
            Backend::Sqlite(records) => records.transition_job(job, previous, next),
            Backend::Postgres(records) => records.transition_job(job, previous, next),
        }
    }

    /// Opens the records `place` names, makes what is missing, and records
    /// which repository and host the project is.
    ///
    /// # Errors
    /// The errors of the back end, and of reading or making the project's
    /// identity.
    pub fn open(place: Place) -> Result<Store, Error> {
        let root = place.folder.parent().unwrap_or(Path::new("."));
        let (repo, host) = (repo::repo_of(root), repo::host());
        let (backend, id, shown) = match &place.kept {
            Kept::File(folder) => {
                let records = Sqlite::open(folder)?;
                let id = records.name_project(&place::new_identity(folder)?, &repo, &host)?;
                let shown = records.path().display().to_string();
                (Backend::Sqlite(records), id, shown)
            }
            Kept::Database { url, id } => {
                let records = Postgres::open(url, id)?;
                records.name_project(id, &repo, &host)?;
                let shown = records.endpoint().to_owned();
                (Backend::Postgres(Box::new(records)), id.clone(), shown)
            }
        };
        let store = Store {
            backend,
            place,
            project: Project { id, repo, host },
            shown,
        };
        lost::record_lost_runs(&store)?;
        Ok(store)
    }

    /// The project's `.super-code` folder.
    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.place.folder
    }

    /// Where the records are, for a person: the file, or the database
    /// without its password.
    #[must_use]
    pub fn shown(&self) -> &str {
        &self.shown
    }

    /// The project as the records name it.
    #[must_use]
    pub fn project(&self) -> &Project {
        &self.project
    }

    /// Where these records are, for a message: `REPO's records in WHERE`.
    #[must_use]
    pub fn describe(&self) -> String {
        format!("the records of {} in {}", self.project.repo, self.shown)
    }

    /// The schema the tables are in, for a Postgres store.
    ///
    /// # Errors
    /// The errors of the store.
    pub fn schema(&self) -> Result<Option<String>, Error> {
        match &self.backend {
            Backend::Sqlite(_) => Ok(None),
            Backend::Postgres(records) => records.schema().map(Some),
        }
    }

    /// The variables that make a `super-code` started by this one record in
    /// the same place as the same project.
    #[must_use]
    pub fn child_environment(&self) -> Vec<(&'static str, String)> {
        let mut set = vec![(
            place::PROJECT_VARIABLE,
            self.place.folder.display().to_string(),
        )];
        set.push(match &self.place.kept {
            Kept::File(folder) => (place::STORE_VARIABLE, folder.display().to_string()),
            Kept::Database { url, .. } => (place::URL_VARIABLE, url.clone()),
        });
        set
    }

    /// The run with this number, or the newest run when `id` is `None`.
    ///
    /// # Errors
    /// [`Error::RunNotFound`] or [`Error::NoRuns`] when there is none, and
    /// the errors of the store.
    pub fn run(&self, id: Option<i64>) -> Result<RunRecord, Error> {
        let found = match &self.backend {
            Backend::Sqlite(records) => records.run(id)?,
            Backend::Postgres(records) => records.run(id)?,
        };
        match (found, id) {
            (Some(run), _) => Ok(run),
            (None, Some(run)) => Err(Error::RunNotFound {
                run,
                store: self.describe(),
            }),
            (None, None) => Err(Error::NoRuns {
                store: self.describe(),
            }),
        }
    }
}
