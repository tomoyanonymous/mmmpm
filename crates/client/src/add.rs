//! Adding dependencies to a project

use crate::error::{FileError, FileOperation};
use crate::install::{allow_plugins_of, install_resolution, InstallError};
use crate::plugin::PluginError;
use crate::project::{find_project_root, read_lock, relative_path, ProjectError, MANIFEST_FILE};
use crate::registry::{Registry, RegistryError};
use crate::resolve::{resolve, ResolveError};
use mmmpm_common::api::Work;
use mmmpm_common::{validate_package_name, GitReference, PackageNameError};
use semver::{Comparator, Op, Version, VersionReq};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use thiserror::Error;
use toml_edit::{value, DocumentMut, InlineTable, Item, Table, TomlError, Value};

/// Failure to add a dependency to a project
#[derive(Debug, Error)]
pub enum AddError {
    #[error(transparent)]
    Name(#[from] PackageNameError),
    #[error("Failed to parse the version requirement")]
    Requirement(#[source] semver::Error),
    #[error(transparent)]
    Registry(#[from] RegistryError),
    #[error("{registry} has no stable version of '{name}'")]
    NoVersion { name: String, registry: String },
    #[error("Package directory {} not found", .path.display())]
    DirectoryNotFound { path: PathBuf, source: io::Error },
    #[error(transparent)]
    File(#[from] FileError),
    #[error("Failed to parse {MANIFEST_FILE}")]
    ParseManifest(#[from] TomlError),
    #[error("'dependencies' in {MANIFEST_FILE} is not a table")]
    DependenciesNotTable,
    #[error("Failed to parse the updated manifest")]
    ParseUpdatedManifest(#[source] toml::de::Error),
    #[error(transparent)]
    Project(#[from] ProjectError),
    #[error(transparent)]
    Resolve(#[from] ResolveError),
    #[error(transparent)]
    Plugin(#[from] PluginError),
    #[error(transparent)]
    Install(#[from] InstallError),
}

/// Newest version that is not yanked and satisfies the requirement
fn newest_version(work: &Work, requirement: &VersionReq) -> Option<Version> {
    work.releases
        .iter()
        .filter(|release| !release.yanked && requirement.matches(&release.version))
        .map(|release| release.version.clone())
        .max()
}

/// Handle the add command for a package in a registry
///
/// Without a requirement, everything compatible with the newest version is accepted.
pub async fn handle_add(
    package_name: &str,
    requirement: Option<&str>,
    registry: Option<&str>,
    allow_plugins: bool,
) -> Result<(), AddError> {
    validate_package_name(package_name)?;
    let project_root = find_project_root()?;
    let requirement = match requirement {
        Some(requirement) => VersionReq::parse(requirement).map_err(AddError::Requirement)?,
        None => {
            let source = Registry::for_project(registry, &read_lock(&project_root)?)?;
            let unknown = || AddError::NoVersion {
                name: package_name.to_string(),
                registry: source.url().to_string(),
            };
            let work = source.work(package_name).await?.ok_or_else(unknown)?;
            let version = newest_version(&work, &VersionReq::STAR).ok_or_else(unknown)?;
            compatible_with(&version)
        }
    };
    let dependency = Value::from(requirement.to_string());
    add_dependency(
        &project_root,
        package_name,
        dependency,
        registry,
        allow_plugins,
    )
    .await
}

/// Requirement for a version and its compatible successors, such as `^1.2.3`
fn compatible_with(version: &Version) -> VersionReq {
    VersionReq {
        comparators: vec![Comparator {
            op: Op::Caret,
            major: version.major,
            minor: Some(version.minor),
            patch: Some(version.patch),
            pre: version.pre.clone(),
        }],
    }
}

/// Handle the add command for a package in a local directory
pub async fn handle_add_path(
    package_name: &str,
    path: &Path,
    allow_plugins: bool,
) -> Result<(), AddError> {
    let project_root = find_project_root()?;
    let package_root = path
        .canonicalize()
        .map_err(|source| AddError::DirectoryNotFound {
            path: path.to_path_buf(),
            source,
        })?;
    let path = relative_path(&project_root, &package_root);
    let dependency = inline_table(&[("path", &path)]);
    add_dependency(&project_root, package_name, dependency, None, allow_plugins).await
}

/// Handle the add command for a package in a git repository
pub async fn handle_add_git(
    package_name: &str,
    url: &str,
    reference: &GitReference,
    allow_plugins: bool,
) -> Result<(), AddError> {
    let (key, name) = match reference {
        GitReference::Tag(tag) => ("tag", tag),
        GitReference::Rev(rev) => ("rev", rev),
    };
    let dependency = inline_table(&[("git", url), (key, name)]);
    add_dependency(
        &find_project_root()?,
        package_name,
        dependency,
        None,
        allow_plugins,
    )
    .await
}

fn inline_table(fields: &[(&str, &str)]) -> Value {
    InlineTable::from_iter(fields.iter().copied()).into()
}

async fn add_dependency(
    project_root: &Path,
    package_name: &str,
    dependency: Value,
    registry: Option<&str>,
    allow_plugins: bool,
) -> Result<(), AddError> {
    let manifest_path = project_root.join(MANIFEST_FILE);
    let current = fs::read_to_string(&manifest_path)
        .map_err(FileError::at(FileOperation::Read, &manifest_path))?;
    let updated = with_dependency(&current, package_name, dependency)?;

    // Resolve before writing, so that a failure leaves the manifest as it was.
    let manifest = toml::from_str(&updated).map_err(AddError::ParseUpdatedManifest)?;
    let resolution = resolve(project_root, &manifest, registry).await?;
    allow_plugins_of(&resolution, allow_plugins)?;
    fs::write(&manifest_path, updated)
        .map_err(FileError::at(FileOperation::Write, &manifest_path))?;
    install_resolution(project_root, &resolution)?;

    let added = &resolution[package_name];
    println!(
        "Added {package_name} {} ({})",
        added.manifest.version,
        added.location()
    );
    Ok(())
}

/// Set a dependency in the text of a manifest, keeping its comments and formatting.
fn with_dependency(
    manifest: &str,
    package_name: &str,
    dependency: Value,
) -> Result<String, AddError> {
    let mut document = manifest.parse::<DocumentMut>()?;
    let dependencies = document
        .entry("dependencies")
        .or_insert(Item::Table(Table::new()))
        .as_table_like_mut()
        .ok_or(AddError::DependenciesNotTable)?;
    dependencies.insert(package_name, value(dependency));
    Ok(document.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mmmpm_common::api::ReleaseSummary;
    use mmmpm_common::crypto::Digest;

    #[test]
    fn newest_version_is_stable_and_not_yanked() {
        let digest = Digest::of(b"");
        let releases = [
            ("1.9.0", false),
            ("1.10.0", false),
            ("1.11.0", true),
            ("2.0.0-beta", false),
        ];
        let work = Work {
            name: "a".to_string(),
            owner: digest,
            releases: releases
                .iter()
                .map(|(version, yanked)| ReleaseSummary {
                    version: version.parse().unwrap(),
                    digest,
                    created_at: String::new(),
                    yanked: *yanked,
                })
                .collect(),
        };
        let version = newest_version(&work, &VersionReq::STAR).unwrap();
        assert_eq!(compatible_with(&version).to_string(), "^1.10.0");
    }

    #[test]
    fn path_dependency_keeps_comments() {
        let updated = with_dependency(
            "name = \"app\" # title\n\n[dependencies]\n# local\na = { path = \"../a\" }\n",
            "b",
            inline_table(&[("path", "../b")]),
        )
        .unwrap();
        assert_eq!(
            updated,
            "name = \"app\" # title\n\n[dependencies]\n# local\na = { path = \"../a\" }\nb = { path = \"../b\" }\n"
        );
    }
}
