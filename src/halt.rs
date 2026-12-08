//! Provides the halt, a stop of all work on a fault of the workflow itself, to
//! support failing fast and loud so that no agent works on after the workflow broke.

use crate::error::Error;
use crate::store::Store;

/// A skill that a config names does not exist, or `super-skills` is missing.
pub const SKILL_MISSING: &str = "skill-missing";
/// `super-skills` failed or refused a skill that it holds.
pub const SKILLS_FAILED: &str = "skills-failed";

/// The variable `super-code run` sets to its own run id for the agent it starts.
pub const RUN_VARIABLE: &str = "SUPER_CODE_RUN";

/// True for a code of lowercase words joined by hyphens, as `skill-missing`.
#[must_use]
pub fn is_code(text: &str) -> bool {
    crate::config::is_purpose_name(text)
}

/// The run whose agent called this process, from the environment.
#[must_use]
pub fn calling_run() -> Option<i64> {
    std::env::var(RUN_VARIABLE).ok()?.trim().parse().ok()
}

/// Records a halt and returns the error that reports it.
#[must_use]
pub fn raise(store: &Store, code: &str, message: &str) -> Error {
    match store.raise_halt(code, message, calling_run()) {
        Ok(_) => Error::Halted {
            code: code.to_owned(),
            message: message.to_owned(),
        },
        Err(error) => error,
    }
}

/// Refuses to start work while a halt is open.
///
/// # Errors
/// [`Error::Halted`] with the oldest open halt, and the errors of the store.
pub fn refuse_if_open(store: &Store) -> Result<(), Error> {
    match store.open_halt()? {
        Some(halt) => Err(Error::Halted {
            code: halt.code,
            message: halt.message,
        }),
        None => Ok(()),
    }
}
