//! Provides complete routing presets, to support provider-specific installs
//! so that every purpose has an explicit route and existing files survive.

use std::fs;

use super::{ConfigError, Configs, DEFAULT_NAME, MIXED_PROFILE};
use crate::vendors::VendorName;

/// Fingerprint of the original Claude-only default (see the upgrade fixture).
/// Even a comment change marks the file as owned by the project.
const ORIGINAL_DEFAULT: &str = "32411e0c47de88a360b998224bff89d3b51134b79cec47b7bd1d1fd9bdefb7ca";

#[derive(Clone, Copy)]
pub(crate) enum Preset {
    Claude,
    Codex,
    Agy,
    CodexAgy,
    Mixed,
}

impl Preset {
    pub(crate) fn vendor(self) -> Option<VendorName> {
        match self {
            Self::Claude => Some(VendorName::Claude),
            Self::Codex => Some(VendorName::Codex),
            Self::Agy => Some(VendorName::Agy),
            Self::CodexAgy | Self::Mixed => None,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Mixed => "mixed",
            _ => self.vendor().map_or(MIXED_PROFILE, VendorName::as_str),
        }
    }

    fn text(self) -> &'static str {
        match self {
            Self::Claude => include_str!("providers/claude.yaml"),
            Self::Codex => include_str!("providers/codex.yaml"),
            Self::Agy => include_str!("providers/agy.yaml"),
            Self::CodexAgy => include_str!("codex-agy.yaml"),
            Self::Mixed => super::DEFAULT_TEXT,
        }
    }
}

impl Configs {
    /// A bare init can undo an earlier provider selection while keeping
    /// its default file intact for jobs which already refer to that file.
    pub(crate) fn has_provider_default(&self) -> Result<bool, ConfigError> {
        let path = self.path(DEFAULT_NAME);
        match fs::read_to_string(&path) {
            Ok(text) => Ok(
                [Preset::Codex, Preset::Claude, Preset::Agy, Preset::CodexAgy]
                    .iter()
                    .any(|preset| preset.text() == text)
                    || crate::packets::sha256(text.as_bytes()) == ORIGINAL_DEFAULT,
            ),
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(source) => Err(ConfigError::Read { path, source }),
        }
    }

    pub(crate) fn install(&self, preset: Preset) -> Result<(&'static str, bool), ConfigError> {
        let text = preset.text();
        for name in [DEFAULT_NAME, preset.name()] {
            if self.write_missing(name, text)? {
                return Ok((name, true));
            }
            let path = self.path(name);
            let existing = fs::read_to_string(&path).map_err(|source| ConfigError::Read {
                path: path.clone(),
                source,
            })?;
            if existing == text {
                return Ok((name, false));
            }
        }
        Err(ConfigError::ProfileConflict {
            path: self.path(preset.name()),
        })
    }
}
