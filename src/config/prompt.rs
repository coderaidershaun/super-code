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

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct VendorEntry {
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
    #[serde(default)]
    default: Levels,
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

    /// The notes the binary carries.
    #[must_use]
    pub fn built_in() -> PromptNotes {
        PromptNotes::parse(DEFAULT_TEXT, Path::new("config-prompt.yaml"))
            .expect("the built-in notes are checked by a test")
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

    /// Every `append` id names a text and every `like` names a model.
    fn check(&self) -> Result<(), String> {
        let mut layers: Vec<&Layer> = vec![&self.default.base, &self.attended];
        layers.extend(self.default.effort.values());
        for (vendor, entry) in &self.vendors {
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
            .flat_map(|layer| layer.append.iter().flatten());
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

    /// The notes for `receiver`. The lookup never fails: a vendor the file
    /// has no entry for gets the `default` layers and nothing appended, since
    /// nothing is known about its harness; an unknown model takes its
    /// vendor's layers; an effort no layer names adds nothing.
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
        layers.push(&vendor.base);
        layers.extend(at_effort(&vendor.effort, effort));
        if let Some((_, entry)) = model_entry {
            let like = entry
                .like
                .as_deref()
                .and_then(|like| self.like_target(like));
            if let Some((like_vendor, like_model)) = like {
                layers.extend([&like_vendor.base, &like_model.base]);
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
        self.merge(resolved, &layers)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn receiver(vendor: VendorName, model: Option<&str>, effort: Option<Effort>) -> Receiver {
        Receiver {
            vendor,
            model: model.map(str::to_owned),
            effort,
            attended: false,
        }
    }

    const LAYERED: &str = "\
texts: { a: Text A., b: Text B. }
default:
  base: { checks: { goal: [major, Goal?], force: [minor, Force?] }, guide: All. }
vendors:
  claude:
    base: { guide: Claude., append: [a] }
    effort:
      low: { checks: { force: null } }
    models:
      opus:
        base: { checks: { steps: [major, Steps?] }, guide: Opus. }
        effort:
          high: { append: [], checks: { goal: [advice, Goal here?] } }
";

    fn layered(model: Option<&str>, effort: Option<Effort>) -> Notes {
        let file = PromptNotes::parse(LAYERED, Path::new("test.yaml")).expect("valid");
        file.lookup(&receiver(VendorName::Claude, model, effort))
    }

    #[test]
    fn an_effort_inherits_its_model_and_a_model_its_vendor() {
        let notes = layered(Some("opus"), Some(Effort::Medium));
        assert_eq!(notes.resolved, "claude/opus/medium");
        assert_eq!(notes.guide, "All. Claude. Opus.");
        let ids: Vec<&str> = notes.checks.keys().map(String::as_str).collect();
        assert_eq!(ids, ["force", "goal", "steps"]);
        assert_eq!(notes.append, ["Text A."]);
    }

    #[test]
    fn a_later_layer_replaces_or_removes_a_check_and_an_empty_append_clears() {
        let high = layered(Some("opus"), Some(Effort::High));
        assert_eq!(high.checks["goal"].0, Severity::Advice);
        assert!(high.append.is_empty());
        let low = layered(Some("opus"), Some(Effort::Low));
        assert!(!low.checks.contains_key("force"));
    }

    #[test]
    fn an_unknown_model_takes_the_vendor_layers_and_the_same_input_gives_the_same_notes() {
        let unknown = layered(Some("claude-next-9"), None);
        assert_eq!(unknown.resolved, "claude/(default)/-");
        assert_eq!(unknown.guide, "All. Claude.");
        assert_eq!(unknown, layered(Some("claude-next-9"), None));
    }

    #[test]
    fn a_vendor_with_no_entry_gets_the_default_layers_and_a_text_must_exist() {
        let file = PromptNotes::parse(LAYERED, Path::new("test.yaml")).expect("valid");
        let codex = file.lookup(&receiver(VendorName::Codex, Some("gpt-6-luna"), None));
        assert_eq!(codex.resolved, "default");
        assert_eq!(codex.guide, "All.");
        assert_eq!(codex.checks.len(), 2);
        assert!(codex.append.is_empty());
        let broken = "vendors: { claude: { base: { append: [missing] } } }";
        assert!(PromptNotes::parse(broken, Path::new("test.yaml")).is_err());
    }

    #[test]
    fn the_built_in_notes_parse_and_name_only_texts_they_hold() {
        let notes = PromptNotes::built_in();
        for vendor in [VendorName::Claude, VendorName::Codex, VendorName::Agy] {
            assert!(notes.vendors.contains_key(&vendor), "{vendor:?}");
        }
    }

    #[test]
    fn an_alias_and_the_full_id_give_the_same_notes() {
        let notes = PromptNotes::built_in();
        let alias = notes.lookup(&receiver(
            VendorName::Claude,
            Some("opus"),
            Some(Effort::High),
        ));
        let full = notes.lookup(&receiver(
            VendorName::Claude,
            Some("claude-opus-5-5"),
            Some(Effort::High),
        ));
        assert_eq!(alias, full);
        assert_eq!(alias.resolved, "claude/claude-opus-5-5/high");
    }

    #[test]
    fn agy_takes_the_effort_from_the_model_id() {
        let notes = PromptNotes::built_in();
        let suffixed = notes.lookup(&receiver(
            VendorName::Agy,
            Some("gemini-4-hydrogen-xhigh"),
            None,
        ));
        assert_eq!(suffixed.resolved, "agy/gemini-4-hydrogen/xhigh");
        assert!(suffixed.checks.contains_key("overthink"));
    }

    #[test]
    fn a_like_target_gives_its_base_but_not_its_append() {
        let notes = PromptNotes::built_in();
        let inside_agy = notes.lookup(&receiver(
            VendorName::Agy,
            Some("claude-sonnet-5-5"),
            Some(Effort::Low),
        ));
        assert!(inside_agy.checks.contains_key("ideas_unmarked"));
        assert_eq!(inside_agy.append.len(), 2);
    }
}
