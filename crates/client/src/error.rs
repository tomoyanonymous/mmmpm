//! Errors shared by the client modules

use std::error::Error;
use std::fmt;
use std::io;
use std::iter::successors;
use std::path::{Path, PathBuf};

/// Operation on the file system that failed
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileOperation {
    Read,
    Write,
    Create,
    Remove,
}

impl fmt::Display for FileOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Create => "create",
            Self::Remove => "remove",
        })
    }
}

/// Failed access to a file or a directory
#[derive(Debug, thiserror::Error)]
#[error("Failed to {operation} {}", .path.display())]
pub struct FileError {
    pub operation: FileOperation,
    pub path: PathBuf,
    pub source: io::Error,
}

impl FileError {
    /// Conversion from an I/O error for use with `map_err`.
    pub fn at(operation: FileOperation, path: &Path) -> impl FnOnce(io::Error) -> Self + '_ {
        move |source| Self {
            operation,
            path: path.to_path_buf(),
            source,
        }
    }
}

/// Message of an error followed by the messages of its sources, separated by colons.
pub fn error_chain(error: &(dyn Error + 'static)) -> String {
    successors(Some(error), |&error| error.source())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_chain_includes_sources() {
        let error = FileError::at(FileOperation::Read, Path::new("a.toml"))(io::Error::other("x"));
        assert_eq!(error_chain(&error), "Failed to read a.toml: x");
    }
}
