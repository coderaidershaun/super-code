//! Provides the one contract every coding-agent CLI is driven through, to support
//! vendor-agnostic sub-agent runs so that adding or fixing a vendor touches one module.

mod agy;
mod claude;
mod codex;
mod copilot;
mod cursor;
pub mod event;
mod interruption;
pub mod probe;

use std::path::Path;

use serde::{Deserialize, Serialize};

use event::Normaliser;
pub use interruption::Interruption;

/// The coding-agent CLIs that `super-code run` can drive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VendorName {
    Claude,
    Codex,
    Agy,
    Cursor,
    Copilot,
}

impl VendorName {
    pub const ALL: [VendorName; 5] = [
        VendorName::Claude,
        VendorName::Codex,
        VendorName::Agy,
        VendorName::Cursor,
        VendorName::Copilot,
    ];

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            VendorName::Claude => "claude",
            VendorName::Codex => "codex",
            VendorName::Agy => "agy",
            VendorName::Cursor => "cursor",
            VendorName::Copilot => "copilot",
        }
    }

    /// The vendor a stored run names, or `None` for a name no build knows.
    #[must_use]
    pub fn from_stored(name: &str) -> Option<VendorName> {
        VendorName::ALL
            .into_iter()
            .find(|vendor| vendor.as_str() == name)
    }

    #[must_use]
    pub fn vendor(self) -> &'static dyn Vendor {
        match self {
            VendorName::Claude => &claude::Claude,
            VendorName::Codex => &codex::Codex,
            VendorName::Agy => &agy::Agy,
            VendorName::Cursor => &cursor::Cursor,
            VendorName::Copilot => &copilot::Copilot,
        }
    }
}

/// The effort words of `super-code`, the same for every vendor. Each vendor
/// module says how it expresses them.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl Effort {
    pub const ALL: [Effort; 5] = [
        Effort::Low,
        Effort::Medium,
        Effort::High,
        Effort::Xhigh,
        Effort::Max,
    ];

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::Xhigh => "xhigh",
            Effort::Max => "max",
        }
    }

    #[must_use]
    pub fn from_stored(name: &str) -> Option<Effort> {
        Effort::ALL
            .into_iter()
            .find(|effort| effort.as_str() == name)
    }

    /// The levels as one comma-separated list, for messages.
    #[must_use]
    pub fn list(levels: &[Effort]) -> String {
        let names: Vec<&str> = levels.iter().map(|effort| effort.as_str()).collect();
        names.join(", ")
    }
}

/// What the caller asked one vendor to run.
pub struct Request<'a> {
    pub model: Option<&'a str>,
    pub effort: Option<Effort>,
    pub cwd: &'a Path,
    /// The vendor session to continue, when the run resumes an earlier one.
    pub session: Option<&'a str>,
    /// Set when the run must answer with JSON that fits a schema and needs no
    /// tools. A vendor with an option of its own for this passes it.
    pub answer_schema: Option<AnswerSchema<'a>>,
    /// Set when the vendor's own sub-agent tool must be off, so that the
    /// agent starts other agents only through `super-code run`.
    pub no_subagents: bool,
}

/// A JSON Schema for a run's answer, as text and as a file that holds it.
#[derive(Clone, Copy)]
pub struct AnswerSchema<'a> {
    pub text: &'a str,
    pub file: &'a Path,
}

/// Where the vendor reads the prompt from.
#[derive(Debug, PartialEq, Eq)]
pub enum PromptVia {
    Stdin,
    /// The prompt replaces [`PROMPT_SLOT`] inside the argument at this index.
    Argument(usize),
}

/// Stands for the prompt in a vendor's arguments, so the recorded command stays
/// short however long the prompt is.
pub const PROMPT_SLOT: &str = "<prompt>";

/// The vendor's own command line for one request, without the binary name.
pub struct Invocation {
    pub args: Vec<String>,
    pub prompt_via: PromptVia,
    /// Environment variables that would override a flag `super-code` passes.
    pub env_remove: Vec<&'static str>,
}

/// A vendor cannot be made to run exactly the model and effort asked for.
#[derive(thiserror::Error, Debug)]
#[error("{vendor} cannot run {problem}; it accepts {accepts}; pass --allow-inexact to run anyway")]
pub struct Refusal {
    pub vendor: &'static str,
    pub problem: String,
    pub accepts: String,
}

impl Refusal {
    /// The refusal without its advice, as the record of a run that went ahead.
    #[must_use]
    pub fn reason(&self) -> String {
        format!(
            "{} cannot run {}; it accepts {}",
            self.vendor, self.problem, self.accepts
        )
    }
}

/// What an agent needs to know about a vendor before it calls it.
pub struct Facts {
    pub title: &'static str,
    pub binary: &'static str,
    /// `real-run` when runs on a real machine proved the module, `documentation`
    /// when it was built from the vendor's documentation alone.
    pub proof: &'static str,
    pub effort: &'static str,
    pub models: &'static str,
    /// True when the vendor's CLI has its own option that holds the answer
    /// to a JSON Schema, so the schema need not be put into the prompt.
    pub constrains_answer: bool,
    /// JSON Schema keywords the vendor's own option refuses. They are taken
    /// out of the copy it gets; `super-code` still checks the answer against them.
    pub refused_schema_keywords: &'static [&'static str],
    pub example_model: &'static str,
    pub example_effort: Effort,
    /// How `super-code` meets the vendor's own interactive session, where an
    /// entry point is built for it.
    pub harness: Option<Harness>,
    /// The names of the vendor's own sub-agent tools as its `tool_call`
    /// events show them; empty when they are not known.
    pub subagent_tools: &'static [&'static str],
    /// How [`Request::no_subagents`] is applied, or why it cannot be.
    pub subagent_switch: &'static str,
    /// True when a resumed session reports the cost of the whole session so
    /// far, not of the resumed turn alone.
    pub cost_is_session_total: bool,
}

/// What a vendor's interactive session tells a shell command it runs, and the
/// files that give its person the `/super-code` and `/super-master` commands.
pub struct Harness {
    /// Set in the environment of every shell command the session runs.
    pub marker: &'static str,
    /// Holds the session's effort level, where the vendor sets one.
    pub effort_variable: Option<&'static str>,
    /// Holds `0` when no person attends the session, where the vendor says.
    pub attended_variable: Option<&'static str>,
    /// The project file, from the project's root, that holds the entry point.
    pub entry_path: &'static str,
    pub entry_text: &'static str,
    pub master_path: &'static str,
    pub master_text: &'static str,
}

/// The order in which [`Harness::marker`]s are looked for. A session passes
/// its environment to the agents it starts, so the marker of an outer Claude
/// Code session is often set inside Codex or Antigravity; Claude comes last.
pub const HARNESS_ORDER: [VendorName; 3] = [VendorName::Agy, VendorName::Codex, VendorName::Claude];

/// The vendor whose session runs this process, by its marker, if any.
#[must_use]
pub fn harness_of_environment() -> Option<VendorName> {
    HARNESS_ORDER.into_iter().find(|vendor| {
        let harness = vendor.vendor().facts().harness.as_ref();
        harness.is_some_and(|harness| std::env::var_os(harness.marker).is_some())
    })
}

/// The skill file Codex and Antigravity both read from `.agents/skills/`.
pub(crate) const AGENTS_SKILL_PATH: &str = ".agents/skills/super-code/SKILL.md";
pub(crate) const AGENTS_SKILL_TEXT: &str = concat!(
    include_str!("entry/agents-skill.md"),
    "\n",
    include_str!("entry/steps.md")
);
pub(crate) const AGENTS_MASTER_PATH: &str = ".agents/skills/super-master/SKILL.md";
pub(crate) const AGENTS_MASTER_TEXT: &str = concat!(
    include_str!("entry/agents-master.md"),
    "\n",
    include_str!("entry/master-steps.md")
);

/// One coding-agent CLI: how to call it headless with all permissions, and how
/// to read what it streams.
pub trait Vendor: Sync {
    fn name(&self) -> VendorName;

    fn facts(&self) -> &'static Facts;

    /// A host session identifier when the interactive CLI exposes one.
    fn interactive_session_id(&self) -> Option<String> {
        None
    }

    /// Refuses a model and effort the vendor would drop, lower or cannot express.
    ///
    /// # Errors
    /// [`Refusal`] names what the vendor does accept.
    fn check(&self, request: &Request<'_>) -> Result<(), Refusal>;

    fn invocation(&self, request: &Request<'_>) -> Invocation;

    /// A reader for one run's stream. It keeps state between lines.
    fn normaliser(&self) -> Box<dyn Normaliser>;

    /// The models the vendor offers, one per line, as far as they can be
    /// learned without spending tokens. May run the vendor's CLI.
    fn models(&self) -> Vec<String>;
}
