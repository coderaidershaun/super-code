//! The error of the commands and the helpers they share. A failure that
//! involves a file carries its path, so the user learns where it happened, not
//! just what went wrong.

use std::path::PathBuf;

/// Failure of a command or of a helper that commands share, such as printing
/// to stdout.
///
/// `main` prints the error, then each of its sources, on one line after
/// `error: `. So a text starts lower-case, has no full stop and no `error:` of
/// its own, and leaves the underlying error to `#[source]`.
#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error("io error at {}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("walk failed at {}", path.display())]
    Walk {
        path: PathBuf,
        #[source]
        source: ignore::Error,
    },

    #[error("{} is a symbolic link; super-code does not write through one", path.display())]
    SymbolicLink { path: PathBuf },

    #[error("failed to write to stdout")]
    Stdout {
        #[source]
        source: std::io::Error,
    },
}
