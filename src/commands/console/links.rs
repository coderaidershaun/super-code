//! Provides checks for symbolic links, to support safe setup so that a project file cannot
//! redirect a write outside the project.

use std::fs;
use std::path::Path;

/// True when `path` is a symbolic link, whether or not the link points at
/// something that exists.
pub(in crate::commands) fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink())
}

/// Check the project-relative destination including intermediate directories.
/// A shared skills directory may itself be a link to another project.
pub(in crate::commands) fn check_destination(
    project: &Path,
    path: &Path,
) -> Result<(), crate::error::Error> {
    for component in path.ancestors().take_while(|part| *part != project) {
        if is_symlink(component) {
            return Err(crate::error::Error::SymbolicLink {
                path: component.to_owned(),
            });
        }
    }
    Ok(())
}
