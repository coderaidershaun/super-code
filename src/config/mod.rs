//! Provides the purpose configs of a project, to support deterministic sub-agent
//! calls so that a file, not the calling agent, decides vendor, model, effort and skills.

pub mod orchestration;
pub mod policy;
mod presets;
pub mod prompt;
pub mod root;
pub mod switches;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::vendors::{Effort, Refusal, Request, VendorName};
pub(crate) use presets::Preset;

/// The folder of a project that holds its configs, its job folders and its database settings.
pub const FOLDER: &str = ".super-code";
pub const DEFAULT_NAME: &str = "default";
/// The tiers an orchestrator starts agents on, smallest first; each is the
/// purpose `tier-<tier>` of the configs.
pub const TIERS: [&str; 4] = ["small", "standard", "strong", "frontier"];

/// The tier of a `challenger`: a top model of another family when the config
/// names one as `tier-challenger`, else `tier-frontier`.
pub const CHALLENGER: &str = "challenger";

/// The purpose a tier runs as.
#[must_use]
pub fn tier_purpose(tier: &str) -> String {
    format!("tier-{tier}")
}
const DEFAULT_TEXT: &str = include_str!("default.yaml");
pub const MIXED_PROFILE: &str = "codex-agy";

/// Whether `text` is the default config exactly as `super-code` writes it.
#[must_use]
pub fn is_default_text(text: &str) -> bool {
    text == DEFAULT_TEXT
}

/// What one purpose runs on.
#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    pub vendor: VendorName,
    pub model: String,
    pub effort: Effort,
    #[serde(default)]
    pub skills: Vec<String>,
}

impl Agent {
    /// Refuses a model and effort that the vendor would not run exactly.
    ///
    /// # Errors
    /// The vendor's [`Refusal`].
    pub fn check(&self) -> Result<(), Refusal> {
        self.vendor.vendor().check(&Request {
            model: Some(&self.model),
            effort: Some(self.effort),
            cwd: Path::new("."),
            session: None,
            answer_schema: None,
            no_subagents: false,
        })
    }
}

/// A purpose as one config answers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// The config the caller named.
    pub config: String,
    /// The file that held the purpose: the named config's, or the default's.
    pub file: String,
    pub purpose: String,
    pub agent: Agent,
}

#[derive(thiserror::Error, Debug)]
pub enum ConfigError {
    #[error("failed to read {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to write {}", path.display())]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("{} already holds different routes. Rename it or choose another profile to preserve your edits", path.display())]
    ProfileConflict { path: PathBuf },

    #[error("{} is not a valid config", path.display())]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_yaml_ng::Error,
    },

    #[error("{} names the purpose `{purpose}`; a purpose is lowercase words joined by hyphens", path.display())]
    PurposeName { path: PathBuf, purpose: String },

    #[error("{}, purpose {purpose}", path.display())]
    Inexact {
        path: PathBuf,
        purpose: String,
        #[source]
        source: Refusal,
    },

    #[error("no config named `{name}`: {} does not exist; the configs are: {existing}", path.display())]
    NoConfig {
        name: String,
        path: PathBuf,
        existing: String,
    },

    #[error("{} is not valid: {problem}", path.display())]
    PromptNotes { path: PathBuf, problem: String },

    #[error("`{name}` names config-{name}.yaml, which is not a config of purposes")]
    NotPurposes { name: String },

    #[error("no purpose `{purpose}` in {searched}; the purposes are: {existing}")]
    NoPurpose {
        purpose: String,
        searched: String,
        existing: String,
    },
}

/// True for lowercase words of letters and digits joined by single hyphens.
#[must_use]
pub fn is_purpose_name(name: &str) -> bool {
    let is_word = |word: &str| {
        !word.is_empty()
            && word
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    };
    name.split('-').all(is_word)
}

#[must_use]
pub fn file_name(config: &str) -> String {
    format!("config-{config}.yaml")
}

/// The configs of one project folder.
pub struct Configs {
    folder: PathBuf,
}

impl Configs {
    /// The configs in `project`'s `.super-code` folder.
    #[must_use]
    pub fn of(project: &Path) -> Configs {
        Configs {
            folder: project.join(FOLDER),
        }
    }

    #[must_use]
    pub fn path(&self, config: &str) -> PathBuf {
        self.folder.join(file_name(config))
    }

    /// Writes the default config that the binary carries, unless the file is
    /// there. Returns whether it wrote.
    ///
    /// # Errors
    /// [`ConfigError::Write`].
    pub fn write_default(&self) -> Result<bool, ConfigError> {
        self.write_missing(DEFAULT_NAME, DEFAULT_TEXT)
    }

    /// Installs the Claude-free profile as the default for a fresh project.
    /// Existing projects keep their settings and get a named profile.
    ///
    /// # Errors
    /// Returns the path of any file that could not be written.
    pub fn write_mixed(&self) -> Result<(&'static str, bool), ConfigError> {
        self.install(Preset::CodexAgy)
    }

    fn write_missing(&self, name: &str, text: &str) -> Result<bool, ConfigError> {
        let path = self.path(name);
        if path.exists() {
            return Ok(false);
        }
        let written = ensure_folder(&self.folder)
            .and_then(|()| {
                fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
            })
            .and_then(|mut file| std::io::Write::write_all(&mut file, text.as_bytes()));
        written.map_err(|source| ConfigError::Write { path, source })?;
        Ok(true)
    }

    /// The names of the config files in the folder, in name order.
    ///
    /// # Errors
    /// [`ConfigError::Read`].
    pub fn names(&self) -> Result<Vec<String>, ConfigError> {
        let entries = fs::read_dir(&self.folder).map_err(|source| ConfigError::Read {
            path: self.folder.clone(),
            source,
        })?;
        let mut names: Vec<String> = entries
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter_map(|file| {
                let name = file.strip_prefix("config-")?.strip_suffix(".yaml")?;
                // The prompt notes and the orchestration table share the
                // folder and the file pattern.
                (name != prompt::NAME && name != orchestration::NAME).then(|| name.to_owned())
            })
            .collect();
        names.sort();
        Ok(names)
    }

    /// Every purpose of one config file, checked: known keys only, purpose
    /// names well formed, and each vendor able to run its model and effort.
    ///
    /// # Errors
    /// [`ConfigError::NoConfig`] when the file is missing,
    /// [`ConfigError::NotPurposes`] for the name of the prompt notes, and the errors of
    /// reading, parsing and checking it.
    pub fn load(&self, config: &str) -> Result<BTreeMap<String, Agent>, ConfigError> {
        if config == prompt::NAME || config == orchestration::NAME {
            return Err(ConfigError::NotPurposes {
                name: config.to_owned(),
            });
        }
        let path = self.path(config);
        if !path.exists() {
            return Err(ConfigError::NoConfig {
                name: config.to_owned(),
                existing: self.names().unwrap_or_default().join(", "),
                path,
            });
        }
        let text = fs::read_to_string(&path).map_err(|source| ConfigError::Read {
            path: path.clone(),
            source,
        })?;
        let parsed: Option<BTreeMap<String, Agent>> =
            serde_yaml_ng::from_str(&text).map_err(|source| ConfigError::Parse {
                path: path.clone(),
                source,
            })?;
        // A file of comments only parses as nothing: a config with no purposes.
        let agents = parsed.unwrap_or_default();
        for (purpose, agent) in &agents {
            if !is_purpose_name(purpose) {
                return Err(ConfigError::PurposeName {
                    path,
                    purpose: purpose.clone(),
                });
            }
            agent.check().map_err(|source| ConfigError::Inexact {
                path: path.clone(),
                purpose: purpose.clone(),
                source,
            })?;
        }
        Ok(agents)
    }

    /// What `tier` runs on under `config`; the challenger's tier, when no
    /// config names it, runs as `frontier`.
    ///
    /// # Errors
    /// The errors of [`Configs::resolve`].
    pub fn resolve_tier(&self, config: &str, tier: &str) -> Result<Resolved, ConfigError> {
        match self.resolve(config, &tier_purpose(tier)) {
            Err(ConfigError::NoPurpose { .. }) if tier == CHALLENGER => {
                self.resolve(config, &tier_purpose("frontier"))
            }
            resolved => resolved,
        }
    }

    /// What `purpose` runs on under `config`. A purpose the named config
    /// leaves out is taken from the default config.
    ///
    /// # Errors
    /// [`ConfigError::NoPurpose`] when neither file holds it, and the errors
    /// of [`Configs::load`].
    pub fn resolve(&self, config: &str, purpose: &str) -> Result<Resolved, ConfigError> {
        let mut named = self.load(config)?;
        let resolved = |file: &str, agent: Agent| Resolved {
            config: config.to_owned(),
            file: file.to_owned(),
            purpose: purpose.to_owned(),
            agent,
        };
        if let Some(agent) = named.remove(purpose) {
            return Ok(resolved(&file_name(config), agent));
        }
        let mut searched = file_name(config);
        let mut existing: Vec<String> = named.into_keys().collect();
        if config != DEFAULT_NAME {
            let mut default = self.load(DEFAULT_NAME)?;
            if let Some(agent) = default.remove(purpose) {
                return Ok(resolved(&file_name(DEFAULT_NAME), agent));
            }
            searched = format!("{searched} or {}", file_name(DEFAULT_NAME));
            existing.extend(default.into_keys());
            existing.sort();
            existing.dedup();
        }
        // A config written by an older super-code lacks the purposes added
        // since, such as the tiers; the binary's own default answers them.
        // An older profile without a challenger must keep its own frontier.
        if purpose != "tier-challenger"
            && let Some(agent) = built_in_purposes().remove(purpose)
        {
            return Ok(resolved("built-in", agent));
        }
        Err(ConfigError::NoPurpose {
            purpose: purpose.to_owned(),
            searched,
            existing: existing.join(", "),
        })
    }
}

/// The purposes of the default config the binary carries.
#[must_use]
pub fn built_in_purposes() -> BTreeMap<String, Agent> {
    serde_yaml_ng::from_str(DEFAULT_TEXT).unwrap_or_default()
}

/// The folder ignores everything in Git but itself, the configs and the
/// policy, which are meant to be committed; the run store and the database
/// settings beside them hold prompts, transcripts and a password.
const GITIGNORE: &str = "*\n!.gitignore\n!config-*.yaml\n!policy.md\n";
/// The `.gitignore` of a folder made before the policy, which kept it out.
const GITIGNORE_BEFORE_POLICY: &str = "*\n!.gitignore\n!config-*.yaml\n";

/// Makes `folder` and its `.gitignore`. A `.gitignore` that is already there
/// is the owner's and stays as it is, unless it is super-code's own from
/// before the policy.
///
/// # Errors
/// The error of making the folder or writing the file.
pub fn ensure_folder(folder: &Path) -> std::io::Result<()> {
    fs::create_dir_all(folder)?;
    let ignore = folder.join(".gitignore");
    if ignore.exists() && fs::read_to_string(&ignore)? != GITIGNORE_BEFORE_POLICY {
        return Ok(());
    }
    fs::write(ignore, GITIGNORE)
}
