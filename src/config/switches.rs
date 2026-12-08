//! Provides the two switches of the orchestration table, who approves a build and
//! whether its result is committed onto the person's branch, to support a pipeline
//! that asks nothing by default so that a project can still turn each step back on.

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
    /// super-code brings the job's commits onto the branch the person had
    /// checked out when the job started. The owner wants every result
    /// committed, with anything not done named at the end, not asked about.
    #[default]
    #[serde(rename = "commit")]
    Commit,
    /// The result stays on the job's own branch.
    #[serde(rename = "none")]
    Branch,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::orchestration::{DEFAULT_TEXT, Table};

    #[test]
    fn a_table_without_the_switches_asks_no_one_and_commits_the_result() {
        let text = DEFAULT_TEXT.replace("confirm: none", "");
        let table: Table = serde_yaml_ng::from_str(&text).expect("old table");
        assert_eq!(table.confirm, Confirm::Nobody);
        let text = DEFAULT_TEXT.replace("confirm: none", "confirm: person");
        let table: Table = serde_yaml_ng::from_str(&text).expect("table");
        assert_eq!(table.confirm, Confirm::Person);
        let text = DEFAULT_TEXT.replace("apply: commit", "");
        let table: Table = serde_yaml_ng::from_str(&text).expect("old table");
        assert_eq!(table.apply, Apply::Commit);
        let text = DEFAULT_TEXT.replace("apply: commit", "apply: none");
        let table: Table = serde_yaml_ng::from_str(&text).expect("table");
        assert_eq!(table.apply, Apply::Branch);
    }
}
