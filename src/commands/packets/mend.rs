//! Provides repairs on the merged checkout, to support final verification so that an agent can
//! fix a failed check or rejected commit in place.

use std::fs;
use std::path::{Path, PathBuf};

use super::super::orchestration::checked_table;
use super::JobPlace;
use super::clean::{Setting, minutes, run_in, spend};
use super::merge::worktree_failed;
use crate::commands::run::{Checkpoint, read_record, require_idle, save_record};
use crate::config::orchestration::Rounds;
use crate::error::Error;
use crate::packets::git;
use crate::store::Store;

/// One thing that keeps the merged work from being committed.
pub(super) struct Failure {
    /// The packet of the must; empty for the repository's hooks.
    pub(super) packet: String,
    pub(super) check: String,
    /// The command of the must; `None` for one that rests on an orchestrator's word.
    pub(super) command: Option<String>,
    /// What the command or the hooks printed, the fault first.
    pub(super) said: String,
}

impl Failure {
    pub(super) fn of_hooks(said: String) -> Failure {
        Failure {
            packet: String::new(),
            check: "the repository's hooks".to_owned(),
            command: None,
            said,
        }
    }

    pub(super) fn is_hooks(&self) -> bool {
        self.packet.is_empty()
    }

    /// As `o1 M1`.
    pub(super) fn name(&self) -> String {
        format!("{} {}", self.packet, self.check).trim().to_owned()
    }
}

/// What the fix of a job's merged tree works with.
pub(super) struct Mending<'a> {
    place: &'a JobPlace,
    store: &'a Store,
    config: &'a str,
    merged: &'a Path,
    top: &'a Path,
    base: &'a str,
    rounds: Rounds,
    seconds: u64,
    never: Vec<String>,
    folder: PathBuf,
}

impl<'a> Mending<'a> {
    /// # Errors
    /// The halts of a table or policy with faults.
    pub(super) fn of(
        place: &'a JobPlace,
        store: &'a Store,
        config: &'a str,
        (merged, top, base): (&'a Path, &'a Path, &'a str),
    ) -> Result<Mending<'a>, Error> {
        let table = checked_table(&place.project, store)?;
        Ok(Mending {
            place,
            store,
            config,
            merged,
            top,
            base,
            rounds: table.rounds,
            seconds: table.clean().minutes * 60,
            never: table.never(),
            folder: place.dir.join("verify"),
        })
    }

    /// True when an agent can end `failures` by changing files, and the
    /// table's block count still allows an attempt after the `tried` made: as
    /// in an orchestrator's loop, the failure at the block count blocks.
    pub(super) fn may_try(&self, failures: &[Failure], tried: usize) -> bool {
        let by_files = |failure: &Failure| failure.command.is_some() || failure.is_hooks();
        !failures.is_empty()
            && failures.iter().all(by_files)
            && tried + 1 < self.rounds.block_after as usize
    }

    /// A recorder may finish just before verification is killed on its
    /// next check. Count that repair even after its checkpoint was removed.
    pub(super) fn tried(&self) -> Result<usize, Error> {
        let completed = read_record(&self.folder.join("repairs.json"))?.unwrap_or(0);
        if completed >= self.rounds.block_after as usize {
            return Err(super::job_error(
                &self.place.job,
                "the saved repair count is outside the reviewed rounds",
            ));
        }
        Ok(completed)
    }

    /// An explicit final verdict ends this verification pass. Only a new
    /// verification requested after that verdict starts another budget.
    pub(super) fn reset(&self) -> Result<(), Error> {
        let path = self.folder.join("repairs.json");
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(Error::Io { path, source }),
        }
    }

    /// Resume before a command can change the checkout or accept half a fix.
    pub(super) fn pending(&self) -> Result<Option<usize>, Error> {
        let Some(saved) = Checkpoint::read(&self.folder)? else {
            return Ok(None);
        };
        let number = saved
            .name
            .strip_prefix("fix-")
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|n| *n > 0 && *n < self.rounds.block_after as usize)
            .ok_or_else(|| {
                super::job_error(
                    &self.place.job,
                    "the saved fix number is outside the reviewed rounds",
                )
            })?;
        Ok(Some(number))
    }

    /// One agent run on the merged tree with `failures`; its change is
    /// committed on the job's branch, and the next pass of the checks judges
    /// it. Returns the line of the report.
    ///
    /// # Errors
    /// The halts of a run that cannot start and of git, and the errors of files.
    pub(super) fn mend(&self, failures: &[Failure], tried: usize) -> Result<String, Error> {
        let failed = |error| worktree_failed(self.store, &error);
        let job = &self.place.job;
        let number = tried + 1;
        // As rung 3 of the policy's ladder: the third try goes a tier higher.
        let purpose = match tried < 2 {
            true => "tier-strong",
            false => "tier-frontier",
        };
        let names: Vec<String> = failures.iter().map(Failure::name).collect();
        let names = if failures.is_empty() {
            "the interrupted checks".to_owned()
        } else {
            names.join(", ")
        };
        fs::create_dir_all(&self.folder).map_err(|source| Error::Io {
            path: self.folder.clone(),
            source,
        })?;
        // What a check command left in the tree is not the work.
        if self.pending()?.is_none() {
            git::discard(self.merged).map_err(failed)?;
        }
        let setting = Setting {
            place: self.place,
            store: self.store,
            config: self.config,
            top: self.top,
            base: self.base,
            folder: &self.folder,
            outstanding: None,
        };
        let name = format!("fix-{number}");
        // A label is short; the names of many musts are not.
        let label = format!("fix the merged tree, try {number}");
        let prompt = self.prompt(failures);
        let ran = run_in(
            &setting,
            self.merged,
            (&name, &label),
            (purpose, Some(crate::commands::run::MEND)),
            &prompt,
            self.seconds,
        )?;
        require_idle(self.store, job)?;
        let message =
            format!("super-code: fix {number} of job {job} on the merged tree, for {names}");
        git::commit_all(self.merged, &message, &self.never).map_err(failed)?;
        save_record(&self.folder.join("repairs.json"), &number)?;
        Checkpoint::complete(&self.folder)?;
        let recorded = ran
            .attempts
            .iter()
            .map(|id| self.store.run(Some(*id)))
            .collect::<Result<Vec<_>, _>>()?;
        let time = recorded.iter().map(|run| run.elapsed_ms).sum();
        Ok(format!(
            "Fix {number} on the merged tree: run {} ({purpose}) was given {names}; it ended completed \
             ({}, {}).\n",
            ran.run,
            minutes(time),
            spend(&recorded)
        ))
    }

    fn prompt(&self, failures: &[Failure]) -> String {
        let job = &self.place.job;
        let mut listed = String::new();
        for failure in failures {
            let what = match &failure.command {
                Some(command) => format!("{} `{command}`", failure.name()),
                None => failure.name(),
            };
            listed.push_str(&format!("- {what}:\n"));
            for line in failure.said.trim().lines() {
                listed.push_str(&format!("    {line}\n"));
            }
        }
        format!(
            "## Your task: make the merged work of job {job} pass\n\n\
             super-code merged the work of every orchestrator of job {job} into this folder. \
             Each orchestrator's checks passed in its own worktree. On the merged work this \
             fails:\n\n{listed}\n\
             The brief of the job is {dir}/brief.md, and each orchestrator's job and checks \
             are {dir}/o<k>/job.md and validation.yaml. Consult `super-code check list --packet {dir}/o<k>` for approved command corrections.\n\n\
             Change the files here so that it passes, keeping what each orchestrator built. \
             Do not weaken a test or a check to make it pass, and do not commit: super-code \
             commits your change and then runs every check of the job again.\n\
             End with a short report of what you changed.\n",
            dir = self.place.dir.display(),
        )
    }
}
