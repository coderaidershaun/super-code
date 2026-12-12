//! Provides the two switches of the orchestration table, who approves a build and
//! how its result is delivered, to support unattended work so that the person can
//! choose how it reaches main after seeing the result.

use serde::Deserialize;

/// Who approves a job's build after `packets ready` shows its screen.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Confirm {
    /// No one: the screen is shown as the build starts. The owner finds
    /// approving what they have just described annoying, and stopping the
    /// build is one command away.
    #[default]
    #[serde(rename = "none")]
    Nobody,
    /// The person picks "Build it" and the lead runs `packets confirm`.
    #[serde(rename = "person")]
    Person,
}

/// What happens to a job's result once its clean-up ends.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Apply {
    /// Keep one clean result branch and ask how to deliver it.
    #[default]
    #[serde(rename = "ask")]
    Ask,
    /// Replay the job's commits locally on the original branch.
    #[serde(rename = "commit")]
    Commit,
    /// The result stays on the job's own branch.
    #[serde(rename = "none")]
    Branch,
}

impl Apply {
    /// The spelling used by the project configuration and the job record.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Commit => "commit",
            Self::Branch => "none",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Ask => "Prepare one local branch, then ask how to deliver it.",
            Self::Commit => "Apply locally to the starting branch without a delivery question.",
            Self::Branch => "Leave the result in the merged worktree.",
        }
    }
}
