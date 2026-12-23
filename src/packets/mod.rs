//! Provides the packet of each orchestrator — its job, fitted prompt and validation —
//! as files in the job folder, to support starting orchestrators deterministically so
//! that every orchestrator is held to what the person confirmed.

pub mod coverage;
pub mod flags;
pub mod git;
pub mod newfiles;
pub mod runner;
pub mod scope;
pub mod testfiles;
pub mod validation;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::config::FOLDER;
use validation::Validation;

pub const JOB_FILE: &str = "job.md";
pub const FITTED_FILE: &str = "fitted.md";
pub const VALIDATION_FILE: &str = "validation.yaml";
pub const BRIEF_FILE: &str = "brief.md";
/// The list `super-code orchestrators` saves when its brief is in a job folder.
pub const ORCHESTRATORS_FILE: &str = "orchestrators.txt";
/// The most words of a job.md.
pub const MAX_JOB_WORDS: usize = 600;

/// The folder of job `job` in the project at `project`.
#[must_use]
pub fn job_dir(project: &Path, job: &str) -> PathBuf {
    project.join(FOLDER).join("jobs").join(job)
}

/// The job number of a folder `.super-code/jobs/<N>`, when `dir` is one.
#[must_use]
pub fn job_of_dir(dir: &Path) -> Option<String> {
    let name = dir.file_name()?.to_str()?;
    let jobs = dir.parent()?;
    let is_job = jobs.file_name()? == "jobs"
        && jobs.parent()?.file_name()? == FOLDER
        && name.chars().all(|c| c.is_ascii_digit());
    is_job.then(|| name.to_owned())
}

/// The project a packet folder `<project>/.super-code/jobs/<N>/o<k>` belongs to.
#[must_use]
pub fn project_of_packet(dir: &Path) -> Option<PathBuf> {
    Some(dir.parent()?.parent()?.parent()?.parent()?.to_path_buf())
}

/// A path in the system's temporary folder that no other call takes.
#[must_use]
pub fn scratch_path(prefix: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let count = NEXT.fetch_add(1, Ordering::SeqCst);
    let name = format!("super-code-{prefix}-{}-{nanos}-{count}", std::process::id());
    std::env::temp_dir().join(name)
}

/// The hex sha256 of some bytes.
#[must_use]
pub fn sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The hex sha256 of a file, or of nothing when it is missing.
#[must_use]
pub fn file_hash(path: &Path) -> String {
    sha256(&fs::read(path).unwrap_or_default())
}

/// The labels of `orchestrators.txt`: one `label=<label>` line each, the value
/// plain or as a JSON string, as `super-code orchestrators` prints them.
#[must_use]
pub fn labels_of(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| line.trim().strip_prefix("label="))
        .map(|value| match value.starts_with('"') {
            true => serde_json::from_str(value).unwrap_or_else(|_| value.to_owned()),
            false => value.to_owned(),
        })
        .collect()
}

/// Why a validation file cannot be used.
#[derive(thiserror::Error, Debug)]
pub enum ReadError {
    #[error("cannot read it")]
    Io(#[from] io::Error),
    #[error("{0}")]
    Yaml(String),
}

/// Reads and parses a validation file, without the rules.
///
/// # Errors
/// [`ReadError`] when the file cannot be read or is not the format.
pub fn read_validation(path: &Path) -> Result<Validation, ReadError> {
    let text = fs::read_to_string(path)?;
    serde_yaml_ng::from_str(&text).map_err(|error| ReadError::Yaml(error.to_string()))
}

/// The skeleton `packets new` writes: the format and its rules as comments,
/// and a body that `packets ready` refuses until it is filled.
pub const VALIDATION_SKELETON: &str = "\
# What correct output of this orchestrator's job looks like. `super-code packets ready`
# refuses a file that breaks a rule below.
#
# version: 1.
# good: 1 to 3 sentences, at most 80 words: the outcome the person sees, not steps.
# out_of_scope: optional list of one-line items.
# must: 1 to 12 checks, at least one with `run`. A must that fails is fixed; a must that
#   cannot be met stops the whole request.
# negotiable: 0 to 8 checks. Tried; when one cannot be met, the reason is recorded and
#   the work goes on.
# Each check:
#   id: M1, M2 ... in must; N1, N2 ... in negotiable.
#   check: one sentence on one line, at most 30 words, ending in a full stop: the end
#     state that is true when the work is right. Never a step (\"Add ...\", \"Fix ...\").
#   run: a shell command that super-code runs with sh -c in the tree under test. It
#     must be able to fail. With it, optional: expect: { exit: 0, output_has: [..],
#     output_lacks: [..] } and timeout_s: 600. $SUPER_CODE_BASE is the commit the work
#     started from; $SUPER_CODE_PACKET is this folder, for reference files kept here.
#     Every command runs again after commit and integration. Check observable results.
#     Avoid uncommitted state (git status) and paths specific to one worktree.
#   observe: instead of run, only where no command can show it: where to look and what a
#     reader who did not do the work will see. Name a file or a `backticked` token. No
#     judgement words (clean, good, correct, readable, works ...).
#   waive_only_if: negotiables only, optional: the blocker that would excuse a failure.
version: 1
good: \"\"
must: []
";
