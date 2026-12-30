//! Directory for downloaded packages

use crate::error::{FileError, FileOperation};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;
use thiserror::Error;

/// Environment variable that selects the directory for downloaded packages
const CACHE_DIR_ENV: &str = "MMMPM_CACHE_DIR";

/// Failure to use the cache
#[derive(Debug, Error)]
pub enum CacheError {
    #[error("Could not determine home directory. Set {CACHE_DIR_ENV}")]
    HomeDirectory,
    #[error(transparent)]
    File(#[from] FileError),
}

/// Directory of the cache, which does not have to exist.
pub fn cache_dir() -> Result<PathBuf, CacheError> {
    env::var_os(CACHE_DIR_ENV)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".mmmpm").join("cache")))
        .ok_or(CacheError::HomeDirectory)
}

/// Create a temporary directory in `parent`, from which [`move_into_place`] can move files.
pub fn temporary_directory(parent: &Path) -> Result<TempDir, FileError> {
    fs::create_dir_all(parent).map_err(FileError::at(FileOperation::Create, parent))?;
    tempfile::Builder::new()
        .prefix(".download-")
        .tempdir_in(parent)
        .map_err(FileError::at(FileOperation::Create, parent))
}

/// Move a complete file or directory to its place, so that an interrupted one leaves nothing there.
pub fn move_into_place(complete: &Path, target: &Path) -> Result<(), FileError> {
    match fs::rename(complete, target) {
        // Another process may have finished the same download first.
        Err(_) if target.exists() => Ok(()),
        result => result.map_err(FileError::at(FileOperation::Create, target)),
    }
}
