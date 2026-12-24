//! Provides command errors with context, to support recovery so that people can identify the
//! failed operation and any affected file.

use std::path::PathBuf;

use crate::config::ConfigError;
use crate::skills::SkillsError;
use crate::vendors::Refusal;

/// The exit status of a command that raised or met a halt.
pub const HALT_EXIT: u8 = 3;

/// Failure of a command or of a helper that commands share, such as printing
/// to stdout.
///
/// `main` prints the error, then each of its sources, on one line after
/// `error: `. So a text starts lower-case, has no full stop and no `error:` of
/// its own, and leaves the underlying error to `#[source]`.
#[derive(thiserror::Error, Debug)]
pub enum Error {
    /// A fault of the workflow: `main` prints it as `super-code HALT: <code>:
    /// <message>` and exits with [`HALT_EXIT`].
    #[error("{code}: {message}")]
    Halted { code: String, message: String },

    #[error("io error at {}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("walk failed at {}", path.display())]
    Walk {
        path: PathBuf,
        #[source]
        source: ignore::Error,
    },

    #[error("{} is a symbolic link; super-code does not write through one", path.display())]
    SymbolicLink { path: PathBuf },

    #[error("failed to write to stdout")]
    Stdout {
        #[source]
        source: std::io::Error,
    },

    #[error("cannot draw on the terminal or read its keys")]
    Terminal {
        #[source]
        source: std::io::Error,
    },

    /// The database cannot be reached: `main` prints it as the halt
    /// `store-unreachable`, which nothing records and nothing needs to clear.
    #[error(
        "cannot connect to the database at {endpoint}: {cause}; nothing can be recorded, so no \
         work goes on until it can"
    )]
    StoreUnreachable { endpoint: String, cause: String },

    #[error("run store failed at {}", path.display())]
    Store {
        path: PathBuf,
        #[source]
        source: rusqlite::Error,
    },

    #[error("the database at {endpoint} failed: {cause}")]
    Database { endpoint: String, cause: String },

    #[error("{} uses an unsupported store version. Keep the database and open it with a compatible version of super-code", path.display())]
    StoreOutdated { path: PathBuf },

    #[error("the store at {endpoint} cannot be set up: {problem}")]
    StoreSetup { endpoint: String, problem: String },

    #[error("the database URL cannot be used: {reason}")]
    DatabaseUrl { reason: String },

    #[error(
        "master {master} has reached its limit of {limit} active jobs. Wait for a slot with `super-code master wait {master}`, then retry"
    )]
    MasterLimit { master: i64, limit: i64 },

    #[error("job {job}: {problem}")]
    Job { job: String, problem: String },

    #[error(
        "{count} fault(s) in the packets of job {job}; fix them and run `super-code packets ready {job}` again"
    )]
    PacketsInvalid { count: usize, job: String },

    #[error("no packet: run this inside an orchestrator's run, or pass --packet DIR")]
    NoPacket,

    #[error("{} is not the folder of a packet in this store", dir.display())]
    PacketUnknown { dir: PathBuf },

    #[error("refused: {reason}")]
    CheckRefused { reason: String },

    #[error("check-cannot-run: {packet} {check} in {}. Fix the checkout or command environment and retry", tree.display())]
    CheckLaunch {
        packet: String,
        check: String,
        tree: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("{text}")]
    NotDone { text: String },

    #[error("the halt was not cleared: {reason}")]
    HaltClear { reason: String },

    #[error(transparent)]
    Refused(#[from] Refusal),

    #[error(transparent)]
    Config(#[from] ConfigError),

    #[error(transparent)]
    Skills(#[from] SkillsError),

    #[error("{count} config file(s) are invalid")]
    ConfigsInvalid { count: usize },

    #[error(
        "`{binary}` is not on PATH, so {title} cannot run; `super-code vendors` shows what is installed"
    )]
    NotInstalled {
        binary: &'static str,
        title: &'static str,
    },

    #[error("failed to start `{binary}`")]
    Spawn {
        binary: &'static str,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to stop process {pid}")]
    StopProcess {
        pid: i64,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to read the vendor's output")]
    VendorOutput {
        #[source]
        source: std::io::Error,
    },

    #[error("no prompt: pass it as an argument, with --prompt-file, or on stdin")]
    NoPrompt,

    #[error("failed to read the prompt from stdin")]
    PromptStdin {
        #[source]
        source: std::io::Error,
    },

    #[error("run {run} is not in {store}")]
    RunNotFound { run: i64, store: String },

    #[error("no run is recorded in {store}")]
    NoRuns { store: String },

    #[error("run {run} recorded no session id, so it cannot be resumed")]
    NoSession { run: i64 },

    #[error("run {run} was made with {recorded}, so it cannot be resumed with {requested}")]
    VendorMismatch {
        run: i64,
        recorded: String,
        requested: &'static str,
    },

    #[error("run {run} names vendor {vendor}, which this super-code does not know")]
    UnknownVendor { run: i64, vendor: String },

    #[error("run {run} ended as {status}; `super-code show {run}` gives its record")]
    RunFailed { run: i64, status: &'static str },

    #[error("failed to install the handler for interrupt and terminate signals")]
    SignalHandler,

    #[error("--format is not JSON")]
    FormatNotJson {
        #[source]
        source: serde_json::Error,
    },

    #[error("--format is not a usable JSON Schema: {reason}")]
    FormatNotSchema { reason: String },

    #[error("no decision: {reason}; `super-code show {run}` gives the record of the last attempt")]
    NoDecision { run: i64, reason: String },

    #[error(
        "job {job} paused after run {run} ({reason}). Work is kept. Inspect `super-code sessions {job}` and `super-code show {run}`. When ready, resume with `super-code {command} {job}`"
    )]
    Paused {
        job: String,
        run: i64,
        reason: &'static str,
        command: &'static str,
    },

    #[error(
        "no vendor session found in the environment; pass --vendor claude, codex or agy for the orchestrator"
    )]
    NoHarness,

    #[error(
        "super-code has no /super-code entry point for {vendor}; it has one for claude, codex and agy"
    )]
    NoEntryPoint { vendor: &'static str },

    #[error(
        "left as it is, because it differs from what this super-code writes and may hold your changes: {paths}; pass --force to replace it"
    )]
    EntryChanged { paths: String },
}
