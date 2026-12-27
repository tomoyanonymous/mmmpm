//! Locating a project and reading its manifest

use anyhow::{anyhow, Context, Result};
use mmmpm_common::PackageManifest;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// File name of the package manifest
pub const MANIFEST_FILE: &str = "mmmpm.toml";
/// File name of the lock file
pub const LOCK_FILE: &str = "mmmpm.lock";
/// Directory that exposes the entry file of each dependency to mimium
pub const PACKAGES_DIR: &str = "mmmpm_packages";

/// Find the closest directory with a manifest, starting from the current directory.
pub fn find_project_root() -> Result<PathBuf> {
    let current = std::env::current_dir()
        .and_then(|dir| dir.canonicalize())
        .context("Failed to get the current directory")?;
    current
        .ancestors()
        .find(|dir| dir.join(MANIFEST_FILE).is_file())
        .map(Path::to_path_buf)
        .ok_or_else(|| anyhow!("{MANIFEST_FILE} not found. Run 'mmmpm init <name>' first"))
}

/// Read the manifest of the package in `package_root`.
pub fn read_manifest(package_root: &Path) -> Result<PackageManifest> {
    let path = package_root.join(MANIFEST_FILE);
    let content =
        fs::read_to_string(&path).with_context(|| format!("Failed to read {}", path.display()))?;
    toml::from_str(&content).with_context(|| format!("Failed to parse {}", path.display()))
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
