//! Provides the table of `.super-code/config-orchestration.yaml`, which turns yes/no
//! facts about a job into a pattern and the purposes of its roles, to support the
//! choice of pattern and models so that a file, not a model's whim, decides them.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{ConfigError, FOLDER, ensure_folder, file_name};

/// The name of the table among the configs; no purpose config may take it.
pub const NAME: &str = "orchestration";
/// The pattern when no rule matches.
pub const FREEHAND: &str = "freehand";
const DEFAULT_TEXT: &str = include_str!("orchestration.yaml");

#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Table {
    pub questions: BTreeMap<String, String>,
    #[serde(default)]
    pub patterns: Vec<PatternRule>,
    #[serde(default)]
    pub adds: Vec<AddRule>,
    pub step_up: StepUp,
    pub roles: BTreeMap<String, BTreeMap<String, Role>>,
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
}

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

#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct PatternRule {
    pub pattern: String,
    pub when: Vec<String>,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct AddRule {
    pub add: String,
    pub when: Vec<String>,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct StepUp {
    pub when_any: Vec<String>,
}

#[derive(Deserialize, Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Role {
    pub purpose: String,
    pub step_up: Option<String>,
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

/// One role of a decision: the purpose it starts on, and its step-up.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ChosenRole {
    /// The pattern or addition the role belongs to.
    pub of: String,
    pub role: String,
    pub purpose: String,
    pub step_up: Option<String>,
}

/// The table's answer for one set of facts.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub pattern: String,
    /// The conditions of the rule that chose the pattern; none for freehand.
    pub because: Vec<String>,
    /// Each addition with the conditions that applied it.
    pub adds: Vec<(String, Vec<String>)>,
    /// The facts that started every role on its step-up purpose.
    pub stepped_up_by: Vec<String>,
    pub roles: Vec<ChosenRole>,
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

fn holds(condition: &str, answers: &BTreeMap<String, bool>) -> bool {
    match condition.strip_prefix("not ") {
        Some(fact) => answers.get(fact.trim()) == Some(&false),
        None => answers.get(condition) == Some(&true),
    }
}

fn all_hold(when: &[String], answers: &BTreeMap<String, bool>) -> bool {
    when.iter().all(|condition| holds(condition, answers))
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

    /// Every fault of the table: a condition that names no question, a
    /// pattern or addition with no roles, a purpose that `is_purpose` refuses,
    /// and counts that cannot work.
    #[must_use]
    pub fn faults(&self, is_purpose: &dyn Fn(&str) -> bool) -> Vec<String> {
        let mut faults = Vec::new();
        let conditions = self
            .patterns
            .iter()
            .flat_map(|rule| &rule.when)
            .chain(self.adds.iter().flat_map(|rule| &rule.when))
            .chain(&self.step_up.when_any);
        for condition in conditions {
            let fact = condition.strip_prefix("not ").unwrap_or(condition).trim();
            if !self.questions.contains_key(fact) {
                faults.push(format!("`{condition}` names no question"));
            }
        }
        let named = self
            .patterns
            .iter()
            .map(|rule| &rule.pattern)
            .chain(self.adds.iter().map(|rule| &rule.add));
        for name in named.chain(std::iter::once(&FREEHAND.to_owned())) {
            if self.roles.get(name).is_none_or(BTreeMap::is_empty) {
                faults.push(format!("`{name}` has no roles"));
            }
        }
        for (of, roles) in &self.roles {
            for (role, chosen) in roles {
                let purposes = std::iter::once(&chosen.purpose).chain(&chosen.step_up);
                for purpose in purposes {
                    if !is_purpose(purpose) {
                        faults.push(format!(
                            "{of}.{role} names `{purpose}`, which no config holds"
                        ));
                    }
                }
            }
        }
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

    /// The pattern, additions and roles that `answers` lead to.
    #[must_use]
    pub fn choose(&self, answers: &BTreeMap<String, bool>) -> Choice {
        let matched = self
            .patterns
            .iter()
            .find(|rule| all_hold(&rule.when, answers));
        let (pattern, because) = match matched {
            Some(rule) => (rule.pattern.clone(), rule.when.clone()),
            None => (FREEHAND.to_owned(), Vec::new()),
        };
        let adds: Vec<(String, Vec<String>)> = self
            .adds
            .iter()
            .filter(|rule| all_hold(&rule.when, answers))
            .map(|rule| (rule.add.clone(), rule.when.clone()))
            .collect();
        let stepped_up_by: Vec<String> = self
            .step_up
            .when_any
            .iter()
            .filter(|condition| holds(condition, answers))
            .cloned()
            .collect();
        let groups = std::iter::once(&pattern).chain(adds.iter().map(|(add, _)| add));
        let mut roles = Vec::new();
        for of in groups {
            for (role, chosen) in self.roles.get(of).into_iter().flatten() {
                let (purpose, step_up) = match (&chosen.step_up, stepped_up_by.is_empty()) {
                    (Some(higher), false) => (higher.clone(), None),
                    _ => (chosen.purpose.clone(), chosen.step_up.clone()),
                };
                roles.push(ChosenRole {
                    of: of.clone(),
                    role: role.clone(),
                    purpose,
                    step_up,
                });
            }
        }
        Choice {
            pattern,
            because,
            adds,
            stepped_up_by,
            roles,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answers(yes: &[&str]) -> BTreeMap<String, bool> {
        let table = Table::built_in().expect("built in");
        table
            .questions
            .keys()
            .map(|id| (id.clone(), yes.contains(&id.as_str())))
            .collect()
    }

    #[test]
    fn the_built_in_table_has_no_fault() {
        let table = Table::built_in().expect("built in");
        assert_eq!(table.faults(&|_| true), Vec::<String>::new());
        assert_eq!(table.rounds.on_block, OnBlock::Request);
        assert_eq!(table.confirm, Confirm::Nobody);
        assert!(table.never().contains(&"__pycache__/".to_owned()));
        let clean = table.clean().expect("clean");
        let lenses: Vec<&str> = clean.lenses.iter().map(|lens| lens.lens.as_str()).collect();
        assert_eq!(lenses, LENSES);
    }

    #[test]
    fn a_table_without_confirm_asks_no_one_and_person_asks_the_person() {
        let text = DEFAULT_TEXT.replace("confirm: none", "");
        let table: Table = serde_yaml_ng::from_str(&text).expect("old table");
        assert_eq!(table.confirm, Confirm::Nobody);
        let text = DEFAULT_TEXT.replace("confirm: none", "confirm: person");
        let table: Table = serde_yaml_ng::from_str(&text).expect("table");
        assert_eq!(table.confirm, Confirm::Person);
    }

    #[test]
    fn an_unknown_lens_is_a_fault() {
        let mut table = Table::built_in().expect("built in");
        if let Some(clean) = table.clean.as_mut() {
            clean.lenses[0].lens = "polish".to_owned();
        }
        let faults = table.faults(&|_| true);
        assert_eq!(
            faults,
            vec![
                "clean.lenses names `polish`; a lens is one of prune, ergonomics, architecture, tests, commenting"
            ]
        );
    }

    #[test]
    fn no_fact_gives_freehand_and_its_step_up() {
        let table = Table::built_in().expect("built in");
        let choice = table.choose(&answers(&["checkable"]));
        assert_eq!(choice.pattern, "freehand");
        assert_eq!(choice.roles.len(), 1);
        assert_eq!(choice.roles[0].purpose, "freehand");
        assert_eq!(choice.roles[0].step_up.as_deref(), Some("freehand-hard"));
    }

    #[test]
    fn the_first_rule_wins_and_additions_and_step_up_apply() {
        let table = Table::built_in().expect("built in");
        let choice = table.choose(&answers(&[
            "volume",
            "checkable",
            "decomposable",
            "hard_to_judge",
            "irreversible",
        ]));
        assert_eq!(choice.pattern, "harnessed");
        assert_eq!(choice.adds[0].0, "challenger");
        assert_eq!(choice.stepped_up_by, vec!["irreversible"]);
        assert_eq!(choice.roles[0].purpose, "freehand");
        assert_eq!(choice.roles[1].purpose, "challenger");
    }

    #[test]
    fn an_unknown_question_or_purpose_is_a_fault() {
        let mut table = Table::built_in().expect("built in");
        table.patterns[0].when.push("not shiny".to_owned());
        let faults = table.faults(&|purpose| purpose != "critic");
        assert_eq!(
            faults,
            vec![
                "`not shiny` names no question",
                "critic.critic names `critic`, which no config holds"
            ]
        );
    }
}
