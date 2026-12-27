//! Adding dependencies to a project

use crate::error::{FileError, FileOperation};
use crate::install::{install_project, InstallError};
use crate::project::{find_project_root, relative_path, ProjectError, MANIFEST_FILE};
use crate::resolve::{resolve, ResolveError};
use mmmpm_common::{validate_package_name, PackageNameError, VersionInfo, VersionsResponse};
use semver::{Version, VersionReq};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use thiserror::Error;
use toml_edit::{value, DocumentMut, InlineTable, Item, Table, TomlError};

/// Failure to add a dependency to a project
#[derive(Debug, Error)]
pub enum AddError {
    #[error(transparent)]
    Name(#[from] PackageNameError),
    #[error("Failed to parse the version requirement")]
    Requirement(#[source] semver::Error),
    #[error("Failed to fetch versions from {url}")]
    FetchVersions { url: String, source: reqwest::Error },
    #[error("Failed to parse versions response")]
    ParseVersions(#[source] reqwest::Error),
    #[error("No available version satisfies '{0}'")]
    NoMatchingVersion(VersionReq),
    #[error("Found {name} {version}, but downloading from a registry is not implemented yet")]
    DownloadUnsupported { name: String, version: Version },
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
    Install(#[from] InstallError),
}

/// Get the registry URL from config
fn get_registry_url() -> String {
    // TODO: Read from ~/.mmmpm/config
    "https://registry.mimium.org".to_string()
}

/// Fetch available versions from registry
async fn fetch_versions(
    package_name: &str,
    registry_url: &str,
) -> Result<Vec<VersionInfo>, AddError> {
    let url = format!("{registry_url}/packages/{package_name}/versions");
    let response = reqwest::get(&url)
        .await
        .and_then(|response| response.error_for_status())
        .map_err(|source| AddError::FetchVersions { url, source })?;

    response
        .json::<VersionsResponse>()
        .await
        .map(|body| body.versions)
        .map_err(AddError::ParseVersions)
}

/// Select the newest version that is not yanked and satisfies the requirement.
fn select_version(
    available: &[VersionInfo],
    requirement: &VersionReq,
) -> Result<VersionInfo, AddError> {
    available
        .iter()
        .filter(|info| !info.yanked && requirement.matches(&info.version))
        .max_by(|a, b| a.version.cmp(&b.version))
        .cloned()
        .ok_or_else(|| AddError::NoMatchingVersion(requirement.clone()))
}

/// Handle the add command for a package in a registry
pub async fn handle_add(package_name: &str, requirement: Option<&str>) -> Result<(), AddError> {
    validate_package_name(package_name)?;
    let requirement =
        VersionReq::parse(requirement.unwrap_or("*")).map_err(AddError::Requirement)?;
    let versions = fetch_versions(package_name, &get_registry_url()).await?;
    let selected = select_version(&versions, &requirement)?;

    // TODO: Download and verify the package, then add it like a local dependency.
    Err(AddError::DownloadUnsupported {
        name: package_name.to_string(),
        version: selected.version,
    })
}

/// Handle the add command for a package in a local directory
pub fn handle_add_path(package_name: &str, path: &Path) -> Result<(), AddError> {
    let project_root = find_project_root()?;
    let package_root = path
        .canonicalize()
        .map_err(|source| AddError::DirectoryNotFound {
            path: path.to_path_buf(),
            source,
        })?;

    let manifest_path = project_root.join(MANIFEST_FILE);
    let current = fs::read_to_string(&manifest_path)
        .map_err(FileError::at(FileOperation::Read, &manifest_path))?;
    let updated = with_path_dependency(
        &current,
        package_name,
        &relative_path(&project_root, &package_root),
    )?;

    // Resolve before writing, so that a failure leaves the manifest as it was.
    let manifest = toml::from_str(&updated).map_err(AddError::ParseUpdatedManifest)?;
    resolve(&project_root, &manifest)?;
    fs::write(&manifest_path, updated)
        .map_err(FileError::at(FileOperation::Write, &manifest_path))?;
    install_project(&project_root)?;

    println!("Added {package_name} ({})", package_root.display());
    Ok(())
}

/// Set a path dependency in the text of a manifest, keeping its comments and formatting.
fn with_path_dependency(
    manifest: &str,
    package_name: &str,
    path: &str,
) -> Result<String, AddError> {
    let mut document = manifest.parse::<DocumentMut>()?;
    let dependencies = document
        .entry("dependencies")
        .or_insert(Item::Table(Table::new()))
        .as_table_like_mut()
        .ok_or(AddError::DependenciesNotTable)?;
    dependencies.insert(
        package_name,
        value(InlineTable::from_iter([("path", path)])),
    );
    Ok(document.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use semver::Version;

    fn info(version: &str, yanked: bool) -> VersionInfo {
        VersionInfo {
            version: Version::parse(version).unwrap(),
            checksum: String::new(),
            yanked,
        }
    }

    #[test]
    fn select_version_takes_newest_match() {
        let available = [
            info("1.0.0", false),
            info("1.10.0", false),
            info("1.9.0", false),
            info("1.11.0", true),
            info("2.0.0", false),
        ];
        let select = |requirement: &str| {
            select_version(&available, &VersionReq::parse(requirement).unwrap())
                .map(|info| info.version.to_string())
        };
        assert_eq!(select("^1.0").unwrap(), "1.10.0");
        assert_eq!(select("*").unwrap(), "2.0.0");
        assert!(matches!(select("^3"), Err(AddError::NoMatchingVersion(_))));
    }

    #[test]
    fn path_dependency_keeps_comments() {
        let updated = with_path_dependency(
            "name = \"app\" # title\n\n[dependencies]\n# local\na = { path = \"../a\" }\n",
            "b",
            "../b",
        )
        .unwrap();
        assert_eq!(
            updated,
            "name = \"app\" # title\n\n[dependencies]\n# local\na = { path = \"../a\" }\nb = { path = \"../b\" }\n"
        );
    }
}
