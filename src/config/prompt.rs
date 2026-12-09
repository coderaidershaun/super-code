//! Provides the prompt notes of `.super-code/config-prompt.yaml` and their fixed lookup,
//! to support prompts fitted to the model that receives them so that the same vendor,
//! model and effort always get the same notes.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::{ConfigError, FOLDER, ensure_folder, file_name};
use crate::vendors::{Effort, VendorName};

/// The name of the notes file among the configs; no purpose config may take it.
pub const NAME: &str = "prompt";
const DEFAULT_TEXT: &str = include_str!("prompt.yaml");

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// The prompt is improved.
    Major,
    /// Fixed only when the prompt is improved for a major reason.
    Minor,
    /// Told to the caller; never changes the prompt.
    Advice,
}

/// One yes/no question about a prompt, and what a yes means.
#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Check(pub Severity, pub String);

/// What one layer of the file adds to the notes.
#[derive(Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
struct Layer {
    /// `None` for an id removes that check of an earlier layer.
    #[serde(default)]
    checks: BTreeMap<String, Option<Check>>,
    guide: Option<String>,
    #[serde(default)]
    never: BTreeMap<String, Option<String>>,
    append: Option<Vec<String>>,
}

#[derive(Deserialize, Debug, Default)]
#[serde(deny_unknown_fields)]
struct Levels {
    #[serde(default)]
    base: Layer,
    #[serde(default)]
    effort: BTreeMap<Effort, Layer>,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct ModelEntry {
    /// `vendor/model` whose base layers come before this model's own.
    like: Option<String>,
    #[serde(default)]
    base: Layer,
    #[serde(default)]
    effort: BTreeMap<Effort, Layer>,
}

/// The layers of one model family, whichever vendor's CLI runs the model.
#[derive(Deserialize, Debug, Default)]
#[serde(deny_unknown_fields)]
struct FamilyEntry {
    /// Model id prefixes, after `aliases`, that belong to this family.
    #[serde(default, rename = "match")]
    prefixes: Vec<String>,
    #[serde(default)]
    base: Layer,
    #[serde(default)]
    effort: BTreeMap<Effort, Layer>,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct VendorEntry {
    /// The family of a model that no family's `match` names, or of no model.
    family: Option<String>,
    #[serde(default)]
    aliases: BTreeMap<String, String>,
    #[serde(default)]
    base: Layer,
    #[serde(default)]
    effort: BTreeMap<Effort, Layer>,
    #[serde(default)]
    models: BTreeMap<String, ModelEntry>,
}

/// The whole notes file.
#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct PromptNotes {
    #[serde(default)]
    texts: BTreeMap<String, String>,
    /// Texts added after the others for every unattended receiver of a vendor in the file.
    #[serde(default)]
    always: Vec<String>,
    #[serde(default)]
    default: Levels,
    #[serde(default)]
    families: BTreeMap<String, FamilyEntry>,
    #[serde(default)]
    attended: Layer,
    #[serde(default)]
    vendors: BTreeMap<VendorName, VendorEntry>,
}

/// The agent a prompt is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receiver {
    pub vendor: VendorName,
    pub model: Option<String>,
    pub effort: Option<Effort>,
    /// True when a person answers the agent's questions.
    pub attended: bool,
}

/// The merged notes for one receiver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notes {
    /// Which entries answered, such as `claude/claude-opus-5-5/high` or
    /// `codex/(default)/low`.
    pub resolved: String,
    pub checks: BTreeMap<String, Check>,
    pub guide: String,
    pub never: BTreeMap<String, String>,
    /// The texts to append, in order, as text.
    pub append: Vec<String>,
}

#[must_use]
pub fn path(project: &Path) -> PathBuf {
    project.join(FOLDER).join(file_name(NAME))
}

/// Writes the notes file the binary carries, unless the file is there.
/// Returns whether it wrote.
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

impl PromptNotes {
    /// Reads and checks the project's notes file.
    ///
    /// # Errors
    /// [`ConfigError::Read`] and [`ConfigError::Parse`], and
    /// [`ConfigError::PromptNotes`] for a text or `like` that names nothing.
    pub fn load(project: &Path) -> Result<PromptNotes, ConfigError> {
        let path = path(project);
        let text = fs::read_to_string(&path).map_err(|source| ConfigError::Read {
            path: path.clone(),
            source,
        })?;
        PromptNotes::parse(&text, &path)
    }

    fn parse(text: &str, path: &Path) -> Result<PromptNotes, ConfigError> {
        let notes: PromptNotes =
            serde_yaml_ng::from_str(text).map_err(|source| ConfigError::Parse {
                path: path.to_path_buf(),
                source,
            })?;
        notes.check().map_err(|problem| ConfigError::PromptNotes {
            path: path.to_path_buf(),
            problem,
        })?;
        Ok(notes)
    }

    /// Every `append` id names a text, every `like` a model and every
    /// vendor's `family` a family.
    fn check(&self) -> Result<(), String> {
        let mut layers: Vec<&Layer> = vec![&self.default.base, &self.attended];
        layers.extend(self.default.effort.values());
        for family in self.families.values() {
            layers.push(&family.base);
            layers.extend(family.effort.values());
        }
        for (vendor, entry) in &self.vendors {
            if let Some(family) = &entry.family
                && !self.families.contains_key(family)
            {
                let vendor = vendor.as_str();
                return Err(format!(
                    "{vendor} is of family `{family}`, which is not under families"
                ));
            }
            layers.push(&entry.base);
            layers.extend(entry.effort.values());
            for (model, model_entry) in &entry.models {
                layers.push(&model_entry.base);
                layers.extend(model_entry.effort.values());
                if let Some(like) = &model_entry.like
                    && self.like_target(like).is_none()
                {
                    let vendor = vendor.as_str();
                    return Err(format!(
                        "{vendor}/{model} is like `{like}`, which is no vendor/model of the file"
                    ));
                }
            }
        }
        let ids = layers
            .iter()
            .flat_map(|layer| layer.append.iter().flatten())
            .chain(&self.always);
        for id in ids {
            if !self.texts.contains_key(id) {
                return Err(format!("append names `{id}`, which is not under texts"));
            }
        }
        Ok(())
    }

    fn like_target(&self, like: &str) -> Option<(&VendorEntry, &ModelEntry)> {
        let (vendor, model) = like.split_once('/')?;
        let vendor = VendorName::from_stored(vendor)?;
        let entry = self.vendors.get(&vendor)?;
        Some((entry, entry.models.get(model)?))
    }

    /// The family of `model`: the family whose `match` it starts with, else
    /// the vendor's own.
    fn family_of(&self, vendor: &VendorEntry, model: Option<&str>) -> Option<&FamilyEntry> {
        let matched = model.and_then(|model| {
            self.families.values().find(|family| {
                family
                    .prefixes
                    .iter()
                    .any(|prefix| model.starts_with(prefix.as_str()))
            })
        });
        matched.or_else(|| self.families.get(vendor.family.as_deref()?))
    }

    /// The notes for `receiver`. The lookup never fails: a vendor the file
    /// has no entry for gets the `default` layers and nothing appended, since
    /// nothing is known about its harness; an unknown model takes its
    /// family's and vendor's layers; an effort no layer names adds nothing.
    /// An unattended receiver gets the `always` texts after the others.
    #[must_use]
    pub fn lookup(&self, receiver: &Receiver) -> Notes {
        let (model, effort) = model_and_effort(receiver);
        let Some(vendor) = self.vendors.get(&receiver.vendor) else {
            let mut layers: Vec<&Layer> = vec![&self.default.base];
            layers.extend(at_effort(&self.default.effort, effort));
            if receiver.attended {
                layers.push(&self.attended);
            }
            let mut notes = self.merge("default".to_owned(), &layers);
            notes.append.clear();
            return notes;
        };
        let model = model.map(|model| vendor.aliases.get(&model).cloned().unwrap_or(model));
        let model_entry = model
            .as_deref()
            .and_then(|model| Some((model, vendor.models.get(model)?)));

        let mut layers: Vec<&Layer> = vec![&self.default.base];
        layers.extend(at_effort(&self.default.effort, effort));
        if let Some(family) = self.family_of(vendor, model.as_deref()) {
            layers.push(&family.base);
            layers.extend(at_effort(&family.effort, effort));
        }
        layers.push(&vendor.base);
        layers.extend(at_effort(&vendor.effort, effort));
        if let Some((_, entry)) = model_entry {
            let like = entry
                .like
                .as_deref()
                .and_then(|like| self.like_target(like));
            if let Some((like_vendor, like_model)) = like {
                layers.extend([&like_vendor.base, &like_model.base]);
                layers.extend(at_effort(&like_model.effort, effort));
            }
            layers.push(&entry.base);
            layers.extend(at_effort(&entry.effort, effort));
        }
        if receiver.attended {
            layers.push(&self.attended);
        }

        let model_name = match model_entry {
            Some((name, _)) => name,
            None => "(default)",
        };
        let effort_name = effort.map_or("-", Effort::as_str);
        let resolved = format!("{}/{model_name}/{effort_name}", receiver.vendor.as_str());
        let mut notes = self.merge(resolved, &layers);
        if !receiver.attended {
            notes.append.extend(
                self.always
                    .iter()
                    .map(|id| self.texts[id].trim().to_owned()),
            );
        }
        notes
    }

    fn merge(&self, resolved: String, layers: &[&Layer]) -> Notes {
        let mut checks = BTreeMap::new();
        let mut never = BTreeMap::new();
        let mut guide: Vec<&str> = Vec::new();
        let mut append: &[String] = &[];
        for layer in layers {
            merge_keys(&mut checks, &layer.checks);
            merge_keys(&mut never, &layer.never);
            guide.extend(layer.guide.as_deref().map(str::trim));
            if let Some(ids) = &layer.append {
                append = ids;
            }
        }
        Notes {
            resolved,
            checks,
            guide: guide.join(" "),
            never,
            append: append
                .iter()
                .map(|id| self.texts[id].trim().to_owned())
                .collect(),
        }
    }

    /// Every fixed text of the file, so an improved prompt can be checked for them.
    pub fn texts(&self) -> impl Iterator<Item = &str> {
        self.texts.values().map(|text| text.trim())
    }
}

fn at_effort(levels: &BTreeMap<Effort, Layer>, effort: Option<Effort>) -> Option<&Layer> {
    levels.get(&effort?)
}

fn merge_keys<T: Clone>(into: &mut BTreeMap<String, T>, from: &BTreeMap<String, Option<T>>) {
    for (key, value) in from {
        match value {
            Some(value) => into.insert(key.clone(), value.clone()),
            None => into.remove(key),
        };
    }
}

/// The model id as the file keys it, and the effort. Antigravity puts the
/// effort in the model id (`gemini-4-hydrogen-low`); that suffix is taken off
/// and gives the effort when none was given.
fn model_and_effort(receiver: &Receiver) -> (Option<String>, Option<Effort>) {
    let Some(model) = &receiver.model else {
        return (None, receiver.effort);
    };
    let model = model.trim().to_ascii_lowercase();
    let model = model.trim_end_matches("[1m]").to_owned();
    if receiver.vendor != VendorName::Agy {
        return (Some(model), receiver.effort);
    }
    let suffix = Effort::ALL.into_iter().find_map(|effort| {
        let stem = model.strip_suffix(effort.as_str())?.strip_suffix('-')?;
        Some((stem.to_owned(), effort))
    });
    match suffix {
        Some((stem, effort)) => (Some(stem), receiver.effort.or(Some(effort))),
        None => (Some(model), receiver.effort),
    }
}
