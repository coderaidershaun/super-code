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
/// The keys of tables written before the policy chose the pattern; they are
/// read and ignored, so an old table does not break a job.
pub const LEGACY_KEYS: [&str; 5] = ["questions", "patterns", "adds", "step_up", "roles"];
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

/// The names of the lenses super-code has a prompt for.
pub const LENSES: [&str; 5] = ["prune", "ergonomics", "architecture", "tests", "commenting"];

/// The clean-up after the validated commit.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Clean {
    pub small_below: u64,
    pub small: String,
    pub lenses: Vec<Lens>,
    pub audit: Option<Audit>,
    pub lens_timeout_s: u64,
    /// Left out by tables written before the tests lens existed; those get
    /// the built-in table's.
    pub tests: Option<TestsRule>,
}

/// How the tests lens is held to the coverage it found.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct TestsRule {
    /// The first rule whose file is in the project measures its coverage.
    pub coverage: Vec<CoverageRule>,
    /// The most breaks super-code runs after the lens, one suite run each.
    pub breaks_max: usize,
}

/// A coverage command, for a project that holds the file `when`. It writes
/// LCOV, or a Go cover profile, to `$SUPER_CODE_COVERAGE`.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct CoverageRule {
    pub when: String,
    pub run: String,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Lens {
    pub lens: String,
    pub purpose: String,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Audit {
    pub purpose: String,
    pub fix: String,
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
        let present = [
            self.legacy_questions.is_some(),
            self.legacy_patterns.is_some(),
            self.legacy_adds.is_some(),
            self.legacy_step_up.is_some(),
            self.legacy_roles.is_some(),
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

    /// Every fault of the table: a purpose that `is_purpose` refuses, and
    /// counts that cannot work.
    #[must_use]
    pub fn faults(&self, is_purpose: &dyn Fn(&str) -> bool) -> Vec<String> {
        let mut faults = Vec::new();
        faults.extend(self.clean_faults(is_purpose));
        let rounds = self.rounds;
        let ordered = 0 < rounds.step_up_after
            && rounds.step_up_after < rounds.block_after
            && rounds.block_after <= rounds.max_rounds;
        if !ordered {
            faults.push("loop needs 0 < step_up_after < block_after <= max_rounds".to_owned());
        }
        faults
    }

    /// The clean-up of this table, or of the built-in one when it has none.
    ///
    /// # Errors
    /// [`ConfigError::Parse`] of the built-in table, which a test rules out.
    pub fn clean(&self) -> Result<Clean, ConfigError> {
        let built_in = || {
            Table::built_in()?.clean.ok_or_else(|| ConfigError::Parse {
                path: PathBuf::from(file_name(NAME)),
                source: serde::de::Error::custom("the built-in table has no clean-up"),
            })
        };
        match &self.clean {
            Some(clean) if clean.tests.is_some() => Ok(clean.clone()),
            Some(clean) => Ok(Clean {
                tests: built_in()?.tests,
                ..clean.clone()
            }),
            None => built_in(),
        }
    }

    /// The faults of the clean-up this table runs, its own or the built-in one.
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

    fn clean_faults(&self, is_purpose: &dyn Fn(&str) -> bool) -> Vec<String> {
        let clean = match self.clean() {
            Ok(clean) => clean,
            Err(error) => return vec![error.to_string()],
        };
        let clean = &clean;
        let mut faults = Vec::new();
        let mut named = vec![("clean.small", &clean.small)];
        for lens in &clean.lenses {
            if !LENSES.contains(&lens.lens.as_str()) {
                faults.push(format!(
                    "clean.lenses names `{}`; a lens is one of {}",
                    lens.lens,
                    LENSES.join(", ")
                ));
            }
            if clean
                .lenses
                .iter()
                .filter(|other| other.lens == lens.lens)
                .count()
                > 1
            {
                faults.push(format!("clean.lenses names `{}` twice", lens.lens));
            }
            named.push(("clean.lenses", &lens.purpose));
        }
        if let Some(audit) = &clean.audit {
            named.push(("clean.audit", &audit.purpose));
            named.push(("clean.audit.fix", &audit.fix));
        }
        for (place, purpose) in named {
            if !is_purpose(purpose) {
                faults.push(format!("{place} names `{purpose}`, which no config holds"));
            }
        }
        if clean.lens_timeout_s == 0 {
            faults.push("clean.lens_timeout_s must be more than 0".to_owned());
        }
        faults.dedup();
        faults
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_table_has_no_fault() {
        let table = Table::built_in().expect("built in");
        assert_eq!(table.faults(&|_| true), Vec::<String>::new());
        assert_eq!(table.rounds.on_block, OnBlock::Request);
        assert_eq!(table.confirm, Confirm::Nobody);
        assert!(table.ignored_keys().is_empty());
        assert!(table.never().contains(&"__pycache__/".to_owned()));
        let clean = table.clean().expect("clean");
        let lenses: Vec<&str> = clean.lenses.iter().map(|lens| lens.lens.as_str()).collect();
        assert_eq!(lenses, LENSES);
    }
}
