//! Provides the refusal to write through a symbolic link, to support files
//! super-code writes in a project so that no write lands on whatever a link points
//! at, which can be a file outside the project.

use std::fs;
use std::path::Path;

/// True when `path` is a symbolic link, whether or not the link points at
/// something that exists.
pub(super) fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink())
}
