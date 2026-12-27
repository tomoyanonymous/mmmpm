//! Adding dependencies to a project

use crate::install::install_project;
use crate::project::{find_project_root, relative_path, MANIFEST_FILE};
use crate::resolve::resolve;
use anyhow::{anyhow, bail, Context, Result};
use mmmpm_common::{validate_package_name, VersionInfo, VersionsResponse};
use semver::VersionReq;
use std::fs;
use std::path::Path;
use toml_edit::{value, DocumentMut, InlineTable, Item, Table};

/// Get the registry URL from config
fn get_registry_url() -> String {
    // TODO: Read from ~/.mmmpm/config
    "https://registry.mimium.org".to_string()
}

/// Fetch available versions from registry
async fn fetch_versions(package_name: &str, registry_url: &str) -> Result<Vec<VersionInfo>> {
    let url = format!("{registry_url}/packages/{package_name}/versions");
    let response = reqwest::get(&url)
        .await
        .and_then(|response| response.error_for_status())
        .with_context(|| format!("Failed to fetch versions from {url}"))?;

    response
        .json::<VersionsResponse>()
        .await
        .map(|body| body.versions)
        .context("Failed to parse versions response")
}

/// Select the newest version that is not yanked and satisfies the requirement.
fn select_version(available: &[VersionInfo], requirement: &VersionReq) -> Result<VersionInfo> {
    available
        .iter()
        .filter(|info| !info.yanked && requirement.matches(&info.version))
        .max_by(|a, b| a.version.cmp(&b.version))
        .cloned()
        .ok_or_else(|| anyhow!("No available version satisfies '{requirement}'"))
}

/// Handle the add command for a package in a registry
pub async fn handle_add(package_name: &str, requirement: Option<&str>) -> Result<()> {
    validate_package_name(package_name)?;
    let requirement = VersionReq::parse(requirement.unwrap_or("*"))
        .context("Failed to parse the version requirement")?;
    let versions = fetch_versions(package_name, &get_registry_url()).await?;
    let selected = select_version(&versions, &requirement)?;

    // TODO: Download and verify the package, then add it like a local dependency.
    bail!(
        "Found {package_name} {}, but downloading from a registry is not implemented yet",
        selected.version
    )
}

/// Handle the add command for a package in a local directory
pub fn handle_add_path(package_name: &str, path: &Path) -> Result<()> {
    let project_root = find_project_root()?;
    let package_root = path
        .canonicalize()
        .with_context(|| format!("Package directory {} not found", path.display()))?;

    let manifest_path = project_root.join(MANIFEST_FILE);
    let current = fs::read_to_string(&manifest_path)
        .with_context(|| format!("Failed to read {}", manifest_path.display()))?;
    let updated = with_path_dependency(
        &current,
        package_name,
        &relative_path(&project_root, &package_root),
    )?;

    // Resolve before writing, so that a failure leaves the manifest as it was.
    let manifest = toml::from_str(&updated).context("Failed to parse the updated manifest")?;
    resolve(&project_root, &manifest)?;
    fs::write(&manifest_path, updated)
        .with_context(|| format!("Failed to write {}", manifest_path.display()))?;
    install_project(&project_root)?;

    println!("Added {package_name} ({})", package_root.display());
    Ok(())
}

/// Set a path dependency in the text of a manifest, keeping its comments and formatting.
fn with_path_dependency(manifest: &str, package_name: &str, path: &str) -> Result<String> {
    let mut document = manifest
        .parse::<DocumentMut>()
        .context("Failed to parse mmmpm.toml")?;
    let dependencies = document
        .entry("dependencies")
        .or_insert(Item::Table(Table::new()))
        .as_table_like_mut()
        .ok_or_else(|| anyhow!("'dependencies' in mmmpm.toml is not a table"))?;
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
        assert!(select("^3").is_err());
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
