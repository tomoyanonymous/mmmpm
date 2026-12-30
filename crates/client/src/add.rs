//! Adding dependencies to a project

use crate::error::{FileError, FileOperation};
use crate::install::{allow_plugins_of, install_resolution, InstallError};
use crate::plugin::PluginError;
use crate::project::{find_project_root, relative_path, ProjectError, MANIFEST_FILE};
use crate::resolve::{resolve, ResolveError, Unlocked};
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
    let dependency = requirement
        .map(VersionReq::parse)
        .transpose()
        .map_err(AddError::Requirement)?
        .map_or(Added::Newest, |requirement| {
            Added::Fixed(requirement.to_string().into())
        });
    add_dependency(
        &project_root,
        package_name,
        dependency,
        registry,
        allow_plugins,
    )
    .await
}

/// What the manifest will state for an added package
enum Added {
    Fixed(Value),
    /// Everything compatible with the newest version in the registry that works here
    Newest,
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
    add_dependency(
        &project_root,
        package_name,
        Added::Fixed(dependency),
        None,
        allow_plugins,
    )
    .await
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
        Added::Fixed(dependency),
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
    dependency: Added,
    registry: Option<&str>,
    allow_plugins: bool,
) -> Result<(), AddError> {
    let manifest_path = project_root.join(MANIFEST_FILE);
    let current = fs::read_to_string(&manifest_path)
        .map_err(FileError::at(FileOperation::Read, &manifest_path))?;
    let names = [package_name];
    let (requested, unlocked) = match &dependency {
        Added::Fixed(value) => (value.clone(), Unlocked::Nothing),
        Added::Newest => (
            VersionReq::STAR.to_string().into(),
            Unlocked::Packages(&names),
        ),
    };
    let updated = with_dependency(&current, package_name, requested)?;

    // Resolve before writing, so that a failure leaves the manifest as it was.
    let manifest = toml::from_str(&updated).map_err(AddError::ParseUpdatedManifest)?;
    let resolution = resolve(project_root, &manifest, registry, unlocked).await?;
    let added = &resolution[package_name];
    let updated = match dependency {
        Added::Fixed(_) => updated,
        Added::Newest => {
            let requirement = compatible_with(&added.manifest.version);
            with_dependency(&current, package_name, requirement.to_string().into())?
        }
    };
    allow_plugins_of(&resolution, allow_plugins)?;
    fs::write(&manifest_path, updated)
        .map_err(FileError::at(FileOperation::Write, &manifest_path))?;
    install_resolution(project_root, &resolution)?;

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
