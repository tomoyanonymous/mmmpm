//! Updating the packages of a project

use crate::install::{allow_plugins_of, install_resolution, InstallError};
use crate::plugin::PluginError;
use crate::project::{find_project_root, read_lock, read_manifest, ProjectError, LOCK_FILE};
use crate::resolve::{resolve, ResolveError, Unlocked};
use mmmpm_common::LockedPackage;
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

/// Number of characters of a commit hash that are printed
const SHORT_COMMIT: usize = 10;

/// Failure to update the packages of a project
#[derive(Debug, Error)]
pub enum UpdateError {
    #[error(transparent)]
    Project(#[from] ProjectError),
    #[error(transparent)]
    Resolve(#[from] ResolveError),
    #[error(transparent)]
    Plugin(#[from] PluginError),
    #[error(transparent)]
    Install(#[from] InstallError),
    #[error("'{0}' is not a dependency of this project")]
    UnknownPackage(String),
}

/// Handle the update command
///
/// Packages from a registry get the newest versions that mmmpm.toml allows, and packages from git
/// the commits to which their tags point now. Without `names`, this applies to all packages.
pub async fn handle_update(names: &[String], allow_plugins: bool) -> Result<(), UpdateError> {
    let project_root = find_project_root()?;
    let manifest = read_manifest(&project_root)?;
    let before = read_lock(&project_root)?.packages;
    if let Some(unknown) = names
        .iter()
        .filter(|name| !manifest.dependencies.contains_key(*name))
        .find(|name| !before.iter().any(|package| package.name == **name))
    {
        return Err(UpdateError::UnknownPackage(unknown.clone()));
    }
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let unlocked = if names.is_empty() {
        Unlocked::Everything
    } else {
        Unlocked::Packages(&names)
    };
    let resolution = resolve(&project_root, &manifest, None, unlocked).await?;
    allow_plugins_of(&resolution, allow_plugins)?;
    install_resolution(&project_root, &resolution)?;

    let after: Vec<LockedPackage> = resolution
        .values()
        .map(|package| package.to_locked(&project_root))
        .collect();
    let changes = changes(&before, &after);
    if changes.is_empty() {
        println!("Everything is up to date");
    }
    changes.iter().for_each(|change| println!("{change}"));
    Ok(())
}

/// Describe the differences between two lock files, sorted by package name.
fn changes(before: &[LockedPackage], after: &[LockedPackage]) -> Vec<String> {
    let by_name = |packages: &[LockedPackage]| -> BTreeMap<String, LockedPackage> {
        packages
            .iter()
            .map(|package| (package.name.clone(), package.clone()))
            .collect()
    };
    let (before, after) = (by_name(before), by_name(after));
    before
        .keys()
        .chain(after.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|name| match (before.get(name), after.get(name)) {
            (Some(old), Some(new)) if old != new => Some(describe_change(old, new)),
            (Some(old), None) => Some(format!("Removed {name} {}", describe(old))),
            (None, Some(new)) => Some(format!("Added {name} {}", describe(new))),
            _ => None,
        })
        .collect()
}

/// Describe the change of a package, with its sources if the versions do not show it.
fn describe_change(old: &LockedPackage, new: &LockedPackage) -> String {
    let name = &new.name;
    let (from, to) = (describe(old), describe(new));
    if from != to {
        format!("Updated {name} {from} -> {to}")
    } else if old.source != new.source {
        format!(
            "Changed the source of {name} {to} from {} to {}",
            old.source, new.source
        )
    } else {
        format!("Changed the entry of {name} {to} in {LOCK_FILE}")
    }
}

/// Version of a package, with the commit if it comes from git
fn describe(package: &LockedPackage) -> String {
    package.commit.as_ref().map_or_else(
        || package.version.to_string(),
        |commit| {
            let commit: String = commit.chars().take(SHORT_COMMIT).collect();
            format!("{} ({commit})", package.version)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn locked(name: &str, version: &str, commit: Option<&str>) -> LockedPackage {
        LockedPackage {
            name: name.to_string(),
            version: version.parse().unwrap(),
            source: "registry+url".to_string(),
            other_sources: BTreeSet::new(),
            commit: commit.map(str::to_string),
            subdirectory: None,
            pin: None,
        }
    }

    #[test]
    fn changes_are_described() {
        let before = [
            locked("a", "1.0.0", None),
            locked("b", "1.0.0", Some("0123456789abcdef")),
            locked("c", "1.0.0", None),
            locked("d", "1.0.0", None),
            locked("f", "1.0.0", None),
        ];
        let after = [
            locked("a", "1.1.0", None),
            locked("b", "1.0.0", Some("fedcba9876543210")),
            locked("c", "1.0.0", None),
            locked("e", "2.0.0", None),
            LockedPackage {
                source: "path+../f".to_string(),
                ..locked("f", "1.0.0", None)
            },
        ];
        assert_eq!(
            changes(&before, &after),
            [
                "Updated a 1.0.0 -> 1.1.0",
                "Updated b 1.0.0 (0123456789) -> 1.0.0 (fedcba9876)",
                "Removed d 1.0.0",
                "Added e 2.0.0",
                "Changed the source of f 1.0.0 from registry+url to path+../f",
            ]
        );
    }
}
