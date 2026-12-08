//! Provides the table of `.super-code/config-orchestration.yaml`, the limits every job
//! runs within, to support a pipeline held by program so that rounds, skills, approval,
//! the clean-up and the commit are a file's to set and no agent's to negotiate.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

pub use super::switches::{Apply, Confirm};
use super::{ConfigError, FOLDER, ensure_folder, file_name};

/// The name of the table among the configs; no purpose config may take it.
pub const NAME: &str = "orchestration";
/// The most skills one agent may be given when the table does not say.
pub const SKILLS_MAX: usize = 3;
/// The keys of tables written before the policy chose the pattern and the
/// clean-up was given concerns; they are read and ignored, so an old table
/// does not break a job.
pub const LEGACY_KEYS: [&str; 11] = [
    "questions",
    "patterns",
    "adds",
    "step_up",
    "roles",
    "clean.small_below",
    "clean.small",
    "clean.lenses",
    "clean.audit",
    "clean.lens_timeout_s",
    "clean.tests.breaks_max",
];
pub(super) const DEFAULT_TEXT: &str = include_str!("orchestration.yaml");

#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Table {
    #[serde(default, rename = "questions")]
    legacy_questions: Option<serde_yaml_ng::Value>,
    #[serde(default, rename = "patterns")]
    legacy_patterns: Option<serde_yaml_ng::Value>,
    #[serde(default, rename = "adds")]
    legacy_adds: Option<serde_yaml_ng::Value>,
    #[serde(default, rename = "step_up")]
    legacy_step_up: Option<serde_yaml_ng::Value>,
    #[serde(default, rename = "roles")]
    legacy_roles: Option<serde_yaml_ng::Value>,
    /// The most skills one agent may be given; left out, [`SKILLS_MAX`].
    #[serde(default)]
    pub skills_max: Option<usize>,
    #[serde(rename = "loop")]
    pub rounds: Rounds,
    /// Left out by tables written before the clean-up existed; those get the
    /// clean-up of the built-in table.
    pub clean: Option<Clean>,
    /// Left out by tables written before it existed, as `clean`.
    pub new_files: Option<NewFilesRule>,
    /// Who approves the build; a table written before it existed asks no one.
    #[serde(default)]
    pub confirm: Confirm,
    /// Whether the result is committed onto the person's branch; a table
    /// written before it existed commits it.
    #[serde(default)]
    pub apply: Apply,
}

/// Which new files are never committed.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct NewFilesRule {
    pub never: Vec<String>,
}

/// The clean-up after the validated commit, as the table writes it. A key
/// left out takes the built-in table's value; the keys of the clean-up of
/// lenses are read and ignored.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Clean {
    pub concerns: Option<Vec<Concern>>,
    /// How long the clean-up orchestrator may take, in minutes.
    pub minutes: Option<u64>,
    /// The most agents it may start.
    pub max_runs: Option<usize>,
    pub tests: Option<TestsRule>,
    #[serde(default, rename = "small_below")]
    legacy_small_below: Option<serde_yaml_ng::Value>,
    #[serde(default, rename = "small")]
    legacy_small: Option<serde_yaml_ng::Value>,
    #[serde(default, rename = "lenses")]
    legacy_lenses: Option<serde_yaml_ng::Value>,
    #[serde(default, rename = "audit")]
    legacy_audit: Option<serde_yaml_ng::Value>,
    #[serde(default, rename = "lens_timeout_s")]
    legacy_lens_timeout_s: Option<serde_yaml_ng::Value>,
}

/// One thing the clean-up must see to: a goal, not a method.
#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Concern {
    pub title: String,
    pub description: String,
}

/// The clean-up a job runs: the table's, each key it leaves out from the
/// built-in table.
#[derive(Debug, Clone)]
pub struct Cleanup {
    pub concerns: Vec<Concern>,
    pub minutes: u64,
    pub max_runs: usize,
    pub coverage: Vec<CoverageRule>,
}

/// How a change that removes tests is held to the coverage it found.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct TestsRule {
    /// The first rule whose file is in the project measures its coverage.
    pub coverage: Vec<CoverageRule>,
    #[serde(default, rename = "breaks_max")]
    legacy_breaks_max: Option<serde_yaml_ng::Value>,
}

/// A coverage command, for a project that holds the file `when`. It writes
/// LCOV, or a Go cover profile, to `$SUPER_CODE_COVERAGE`.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct CoverageRule {
    pub when: String,
    pub run: String,
}

/// What a blocked must stops.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum OnBlock {
    /// Every orchestrator of the request.
    Request,
    /// Only the orchestrator whose must is blocked.
    Packet,
}

#[derive(Deserialize, Debug, Clone, Copy)]
#[serde(deny_unknown_fields)]
pub struct Rounds {
    pub step_up_after: u32,
    pub block_after: u32,
    pub max_rounds: u32,
    pub on_block: OnBlock,
}

/// The patterns of new files never committed in the project at `project`:
/// its table's, or the built-in ones when the table cannot be read (`packets
/// start` has refused a broken table before any work is committed).
#[must_use]
pub fn never_of(project: &Path) -> Vec<String> {
    Table::load(project)
        .or_else(|_| Table::built_in())
        .map(|table| table.never())
        .unwrap_or_default()
}

#[must_use]
pub fn path(project: &Path) -> PathBuf {
    project.join(FOLDER).join(file_name(NAME))
}

/// Writes the table the binary carries, unless the file is there. Returns
/// whether it wrote.
///
/// # Errors
/// [`ConfigError::Write`].
pub fn write_default(project: &Path) -> Result<bool, ConfigError> {
    let path = path(project);
    if path.exists() {
        return Ok(false);
    }
    let written =
        ensure_folder(&project.join(FOLDER)).and_then(|()| fs::write(&path, DEFAULT_TEXT));
    written.map_err(|source| ConfigError::Write { path, source })?;
    Ok(true)
}

impl Table {
    /// Reads the project's table, without checking its purposes.
    ///
    /// # Errors
    /// [`ConfigError::Read`] and [`ConfigError::Parse`].
    pub fn load(project: &Path) -> Result<Table, ConfigError> {
        let path = path(project);
        let text = fs::read_to_string(&path).map_err(|source| ConfigError::Read {
            path: path.clone(),
            source,
        })?;
        serde_yaml_ng::from_str(&text).map_err(|source| ConfigError::Parse { path, source })
    }

    /// The table the binary carries.
    ///
    /// # Errors
    /// [`ConfigError::Parse`], which a test rules out.
    pub fn built_in() -> Result<Table, ConfigError> {
        serde_yaml_ng::from_str(DEFAULT_TEXT).map_err(|source| ConfigError::Parse {
            path: PathBuf::from(file_name(NAME)),
            source,
        })
    }

    /// The keys of an older table that are read and ignored.
    #[must_use]
    pub fn ignored_keys(&self) -> Vec<&'static str> {
        let clean = self.clean.as_ref();
        let tests = clean.and_then(|clean| clean.tests.as_ref());
        let present = [
            self.legacy_questions.is_some(),
            self.legacy_patterns.is_some(),
            self.legacy_adds.is_some(),
            self.legacy_step_up.is_some(),
            self.legacy_roles.is_some(),
            clean.is_some_and(|clean| clean.legacy_small_below.is_some()),
            clean.is_some_and(|clean| clean.legacy_small.is_some()),
            clean.is_some_and(|clean| clean.legacy_lenses.is_some()),
            clean.is_some_and(|clean| clean.legacy_audit.is_some()),
            clean.is_some_and(|clean| clean.legacy_lens_timeout_s.is_some()),
            tests.is_some_and(|tests| tests.legacy_breaks_max.is_some()),
        ];
        LEGACY_KEYS
            .into_iter()
            .zip(present)
            .filter_map(|(key, present)| present.then_some(key))
            .collect()
    }

    /// The most skills one agent may be given.
    #[must_use]
    pub fn skills_max(&self) -> usize {
        self.skills_max.unwrap_or(SKILLS_MAX)
    }

    /// Every fault of the table: limits that cannot work, and concerns that
    /// cannot be named on a command line.
    #[must_use]
    pub fn faults(&self) -> Vec<String> {
        let mut faults = Vec::new();
        faults.extend(self.clean_faults());
        let rounds = self.rounds;
        let ordered = 0 < rounds.step_up_after
            && rounds.step_up_after < rounds.block_after
            && rounds.block_after <= rounds.max_rounds;
        if !ordered {
            faults.push("loop needs 0 < step_up_after < block_after <= max_rounds".to_owned());
        }
        faults
    }

    /// The clean-up of this table, each key it leaves out from the built-in one.
    #[must_use]
    pub fn clean(&self) -> Cleanup {
        let built_in = Table::built_in().ok().and_then(|table| table.clean);
        let layers: Vec<&Clean> = self.clean.iter().chain(built_in.iter()).collect();
        Cleanup {
            concerns: layers
                .iter()
                .find_map(|clean| clean.concerns.clone())
                .unwrap_or_default(),
            minutes: layers.iter().find_map(|clean| clean.minutes).unwrap_or(60),
            max_runs: layers.iter().find_map(|clean| clean.max_runs).unwrap_or(12),
            coverage: layers
                .iter()
                .find_map(|clean| clean.tests.as_ref().map(|tests| tests.coverage.clone()))
                .unwrap_or_default(),
        }
    }

    /// The patterns of new files never committed, of this table or the built-in one.
    #[must_use]
    pub fn never(&self) -> Vec<String> {
        match &self.new_files {
            Some(rule) => rule.never.clone(),
            None => Table::built_in()
                .ok()
                .and_then(|table| table.new_files)
                .map(|rule| rule.never)
                .unwrap_or_default(),
        }
    }

    fn clean_faults(&self) -> Vec<String> {
        let clean = self.clean();
        let mut faults = Vec::new();
        if clean.concerns.is_empty() {
            faults.push("clean.concerns names no concern".to_owned());
        }
        for (at, concern) in clean.concerns.iter().enumerate() {
            if !super::is_purpose_name(&concern.title) {
                faults.push(format!(
                    "clean.concerns has the title `{}`; a title is lowercase words joined by \
                     hyphens, such as dead-code",
                    concern.title
                ));
            }
            if clean.concerns[..at]
                .iter()
                .any(|other| other.title == concern.title)
            {
                faults.push(format!("clean.concerns names `{}` twice", concern.title));
            }
        }
        if clean.minutes == 0 || clean.max_runs == 0 {
            faults.push("clean.minutes and clean.max_runs must be more than 0".to_owned());
        }
        faults
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_table_has_no_fault() {
        let table = Table::built_in().expect("built in");
        assert_eq!(table.faults(), Vec::<String>::new());
        assert_eq!(table.rounds.on_block, OnBlock::Request);
        assert_eq!(table.confirm, Confirm::Nobody);
        assert!(table.ignored_keys().is_empty());
        assert!(table.never().contains(&"__pycache__/".to_owned()));
        let titles: Vec<String> = table
            .clean()
            .concerns
            .into_iter()
            .map(|c| c.title)
            .collect();
        assert_eq!(
            titles,
            [
                "prune",
                "ergonomics",
                "architecture",
                "tests",
                "commenting",
                "smells",
                "review"
            ]
        );
    }
}
