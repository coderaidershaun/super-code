//! Provides command checks on the merged branch, to support cleanup so that each proposed
//! change must still pass every packet's requirements.

use std::path::{Path, PathBuf};

use crate::error::Error;
use crate::halt;
use crate::packets::runner::{Place, run_locked};
use crate::packets::validation::{Check, Level};
use crate::store::{PacketRecord, Store};

/// One command check that holds a clean-up change.
struct Gated {
    packet: String,
    dir: PathBuf,
    check: Check,
}

/// The command checks that hold every clean-up change: each must with a
/// command, and each negotiable with a command that passed on the merged tree,
/// so that no change loses what the validated commit had.
pub(super) struct Gate {
    /// The directory lock the command and its validation guard must share.
    pub(super) lock: std::fs::File,
    checks: Vec<Gated>,
    base: String,
    /// The musts no program can run again: the orchestrators' word.
    pub(super) by_word: usize,
}

impl Gate {
    /// # Errors
    /// The halt `packet-missing` when a validation file cannot be read, and the
    /// errors of the store.
    pub(super) fn of(
        store: &Store,
        packets: &[PacketRecord],
        base: &str,
        lock: std::fs::File,
    ) -> Result<Gate, Error> {
        let mut gate = Gate {
            lock,
            checks: Vec::new(),
            base: base.to_owned(),
            by_word: 0,
        };
        for packet in packets {
            let dir = PathBuf::from(&packet.dir);
            let validation = super::super::confirmed_validation(store, packet)?;
            let records = store.checks(&packet.job, &packet.id)?;
            for (level, check) in validation.checks() {
                let passed_on_merge = records
                    .iter()
                    .rev()
                    .find(|record| record.check_id == check.id && record.phase == "verify")
                    .is_some_and(|record| record.result == "pass");
                let gates = match (level, check.run.is_some()) {
                    (Level::Must, true) => true,
                    (Level::Must, false) => {
                        gate.by_word += 1;
                        false
                    }
                    (Level::Negotiable, has_run) => has_run && passed_on_merge,
                };
                if gates {
                    gate.checks.push(Gated {
                        packet: packet.id.clone(),
                        dir: dir.clone(),
                        check: check.clone(),
                    });
                }
            }
        }
        Ok(gate)
    }

    /// Each check's command, for the orchestrator's prompt.
    pub(super) fn commands(&self) -> Vec<String> {
        self.checks
            .iter()
            .filter_map(|gated| gated.check.run.clone())
            .collect()
    }

    /// Runs every check in `tree`; returns each failure with the end of its output.
    ///
    /// # Errors
    /// The halt `check-cannot-run` when a check cannot be started.
    pub(super) fn failures(&self, store: &Store, tree: &Path) -> Result<Vec<String>, Error> {
        let mut failures = Vec::new();
        for gated in &self.checks {
            let env = [
                ("SUPER_CODE_BASE".to_owned(), self.base.clone()),
                (
                    "SUPER_CODE_PACKET".to_owned(),
                    gated.dir.display().to_string(),
                ),
            ];
            let place = Place { tree, env: &env };
            let outcome = run_locked(&gated.check, &place, &self.lock).map_err(|error| {
                let message = format!(
                    "{}: {} cannot run in the clean-up: {error}",
                    gated.packet, gated.check.id
                );
                halt::raise(store, "check-cannot-run", &message)
            })?;
            if !outcome.passed {
                failures.push(format!(
                    "{} {} (`{}`): {}\n{}",
                    gated.packet,
                    gated.check.id,
                    gated.check.run.clone().unwrap_or_default(),
                    outcome.fault.clone().unwrap_or_default(),
                    crate::packets::runner::tail(outcome.output.trim(), 1500)
                ));
            }
        }
        Ok(failures)
    }
}
