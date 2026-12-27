//! Locating a project and reading its manifest

use crate::error::{FileError, FileOperation};
use mmmpm_common::{PackageLock, PackageManifest, LOCK_FORMAT_VERSION};
use serde::de::DeserializeOwned;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use thiserror::Error;

/// File name of the package manifest
pub const MANIFEST_FILE: &str = "mmmpm.toml";
/// File name of the lock file
pub const LOCK_FILE: &str = "mmmpm.lock";
/// Directory that exposes the entry file of each dependency to mimium
pub const PACKAGES_DIR: &str = "mmmpm_packages";

/// Failure to locate a project or to read its manifest
#[derive(Debug, Error)]
pub enum ProjectError {
    #[error("Failed to get the current directory")]
    CurrentDirectory(#[source] io::Error),
    #[error("{MANIFEST_FILE} not found. Run 'mmmpm init <name>' first")]
    NotFound,
    #[error(transparent)]
    File(#[from] FileError),
    #[error("Failed to parse {}", .path.display())]
    Parse {
        path: PathBuf,
        source: Box<toml::de::Error>,
    },
    #[error("{LOCK_FILE} has the format version {0}, which this version of mmmpm does not know")]
    UnknownLockVersion(u32),
}

/// Find the closest directory with a manifest, starting from the current directory.
pub fn find_project_root() -> Result<PathBuf, ProjectError> {
    let current = std::env::current_dir()
        .and_then(|dir| dir.canonicalize())
        .map_err(ProjectError::CurrentDirectory)?;
    current
        .ancestors()
        .find(|dir| dir.join(MANIFEST_FILE).is_file())
        .map(Path::to_path_buf)
        .ok_or(ProjectError::NotFound)
}

/// Read the manifest of the package in `package_root`.
pub fn read_manifest(package_root: &Path) -> Result<PackageManifest, ProjectError> {
    read_toml(package_root.join(MANIFEST_FILE))
}

/// Read the lock file of a project. A project without one has an empty lock.
pub fn read_lock(project_root: &Path) -> Result<PackageLock, ProjectError> {
    let path = project_root.join(LOCK_FILE);
    if !path.exists() {
        return Ok(PackageLock::default());
    }
    let lock: PackageLock = read_toml(path)?;
    if lock.version != LOCK_FORMAT_VERSION {
        return Err(ProjectError::UnknownLockVersion(lock.version));
    }
    Ok(lock)
}

fn read_toml<T: DeserializeOwned>(path: PathBuf) -> Result<T, ProjectError> {
    let content = fs::read_to_string(&path).map_err(FileError::at(FileOperation::Read, &path))?;
    toml::from_str(&content).map_err(|source| ProjectError::Parse {
        path,
        source: Box::new(source),
    })
}

/// Path from `base` to `target`, both canonical, written with `/` on every platform.
pub fn relative_path(base: &Path, target: &Path) -> String {
    let shared = base
        .components()
        .zip(target.components())
        .take_while(|(a, b)| a == b)
        .count();
    if shared == 0 {
        return target.display().to_string();
    }

    let parts: Vec<String> = base
        .components()
        .skip(shared)
        .map(|_| Component::ParentDir)
        .chain(target.components().skip(shared))
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect();
    if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_path_walks_up_and_down() {
        let relative = |base: &str, target: &str| relative_path(Path::new(base), Path::new(target));
        assert_eq!(relative("/w/app", "/w/synth"), "../synth");
        assert_eq!(relative("/w/app", "/w/app/libs/synth"), "libs/synth");
        assert_eq!(relative("/w/app", "/w/app"), ".");
    }
}
