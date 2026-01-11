//! Package dependency management

use anyhow::{anyhow, Context, Result};
use mmmpm_common::{
    LockEntry, PackageLock, PackageManifest, SemVer, SemVerRequirement,
    VersionInfo as RegistryVersionInfo, VersionOperator, VersionsResponse,
};
use std::fs;
use std::path::Path;

/// Get the registry URL from config
fn get_registry_url() -> Result<String> {
    // TODO: Read from ~/.mmmpm/config
    // For now, use a default
    Ok("https://registry.mimium.org".to_string())
}

/// Get cache directory
fn get_cache_dir() -> Result<std::path::PathBuf> {
    let dir = dirs::home_dir()
        .ok_or_else(|| anyhow!("Could not determine home directory"))?
        .join(".mmmpm")
        .join("caches");

    if !dir.exists() {
        fs::create_dir_all(&dir).context("Failed to create cache directory")?;
    }

    Ok(dir)
}

/// Fetch available versions from registry
async fn fetch_versions(
    package_name: &str,
    registry_url: &str,
) -> Result<Vec<RegistryVersionInfo>> {
    let url = format!("{registry_url}/packages/{package_name}/versions");
    let client = reqwest::Client::new();

    let response = client
        .get(&url)
        .send()
        .await
        .context(format!("Failed to fetch versions from {url}"))?;

    let versions_resp: VersionsResponse = response
        .json()
        .await
        .context("Failed to parse versions response")?;

    Ok(versions_resp.versions)
}

/// Version info structure for internal use
#[derive(Debug, Clone)]
struct VersionInfo {
    pub version: SemVer,
    pub checksum: String,
    pub yanked: bool,
}

impl From<RegistryVersionInfo> for VersionInfo {
    fn from(info: RegistryVersionInfo) -> Self {
        VersionInfo {
            version: info.version,
            checksum: info.checksum,
            yanked: info.yanked,
        }
    }
}

/// Resolve the best matching version
fn resolve_version(available: &[VersionInfo], requirement: Option<&str>) -> Result<VersionInfo> {
    // Filter out yanked versions
    let available: Vec<_> = available.iter().filter(|v| !v.yanked).collect();

    if available.is_empty() {
        return Err(anyhow!("No available versions found"));
    }

    // If no requirement, use the latest version
    if requirement.is_none() {
        return Ok(available[0].clone());
    }

    // TODO: Parse requirement and find matching version
    // For now, just return the latest
    Ok(available[0].clone())
}

/// Download package from registry
async fn download_package(
    package_name: &str,
    version: &SemVer,
    registry_url: &str,
    cache_dir: &Path,
) -> Result<std::path::PathBuf> {
    let url = format!("{registry_url}/packages/{package_name}/{version}");

    let client = reqwest::Client::new();
    let _response = client
        .get(&url)
        .send()
        .await
        .context(format!("Failed to download package from {url}"))?;

    let package_dir = cache_dir.join(format!("{package_name}-{version}"));
    fs::create_dir_all(&package_dir).context("Failed to create package directory")?;

    // TODO: Download and extract package content
    // For now, just create the directory

    Ok(package_dir)
}

/// Update mmmpm.toml with new dependency
fn update_manifest(package_name: &str, version: &SemVer, requirement: Option<&str>) -> Result<()> {
    let manifest_path = Path::new("mmmpm.toml");
    if !manifest_path.exists() {
        return Err(anyhow!("mmmpm.toml not found. Run 'mmmpm init' first"));
    }

    let content = fs::read_to_string(manifest_path).context("Failed to read mmmpm.toml")?;
    let mut manifest: PackageManifest =
        toml::from_str(&content).context("Failed to parse mmmpm.toml")?;

    // Parse version requirement (default: ^version)
    let req = if let Some(req_str) = requirement {
        parse_version_requirement(req_str)?
    } else {
        SemVerRequirement::new(VersionOperator::Caret, version.clone())
    };

    manifest.dependencies.insert(package_name.to_string(), req);

    let toml_content = toml::to_string_pretty(&manifest).context("Failed to serialize manifest")?;
    fs::write(manifest_path, toml_content).context("Failed to write mmmpm.toml")?;

    Ok(())
}

/// Parse version requirement string (e.g., "^1.0.0", ">=2.0")
fn parse_version_requirement(req_str: &str) -> Result<SemVerRequirement> {
    let s = req_str.trim();

    let (op, remainder) = match s {
        _ if s.starts_with('^') => (VersionOperator::Caret, &s[1..]),
        _ if s.starts_with(">=") => (VersionOperator::GreaterEqual, &s[2..]),
        _ if s.starts_with('>') => (VersionOperator::Greater, &s[1..]),
        _ if s.starts_with("<=") => (VersionOperator::LessEqual, &s[2..]),
        _ if s.starts_with('<') => (VersionOperator::Less, &s[1..]),
        _ if s.starts_with('=') => (VersionOperator::Equal, &s[1..]),
        _ if s.starts_with('~') => (VersionOperator::Tilde, &s[1..]),
        _ => (VersionOperator::Caret, s),
    };

    let version = parse_semver(remainder)?;
    Ok(SemVerRequirement::new(op, version))
}

/// Parse semantic version string
fn parse_semver(version_str: &str) -> Result<SemVer> {
    let parts: Vec<&str> = version_str.trim().split('.').collect();
    if parts.len() != 3 {
        return Err(anyhow!("Invalid semantic version: {version_str}"));
    }

    let major = parts[0].parse::<u32>().context("Invalid major version")?;
    let minor = parts[1].parse::<u32>().context("Invalid minor version")?;
    let patch = parts[2].parse::<u32>().context("Invalid patch version")?;

    Ok(SemVer::new(major, minor, patch))
}

/// Update lock file with resolved version
fn update_lock_file(package_name: &str, version: &SemVer, checksum: &str) -> Result<()> {
    let lock_path = Path::new("mmmpm.lock");

    let mut lock = if lock_path.exists() {
        let content = fs::read_to_string(lock_path).context("Failed to read mmmpm.lock")?;
        toml::from_str(&content).unwrap_or_else(|_| PackageLock::default())
    } else {
        PackageLock::default()
    };

    lock.dependencies.insert(
        package_name.to_string(),
        LockEntry {
            version: version.clone(),
            checksum: checksum.to_string(),
        },
    );

    let toml_content = toml::to_string_pretty(&lock).context("Failed to serialize lock file")?;
    fs::write(lock_path, toml_content).context("Failed to write mmmpm.lock")?;

    Ok(())
}

/// Create symlink from cache to workspace
fn create_symlink(package_name: &str, cache_path: &Path) -> Result<()> {
    let link_path = Path::new("mmmpm_packages").join(package_name);

    // Create parent directory if needed
    if let Some(parent) = link_path.parent() {
        fs::create_dir_all(parent).context("Failed to create mmmpm_packages directory")?;
    }

    // Remove existing symlink/file
    if link_path.exists() || link_path.symlink_metadata().is_ok() {
        fs::remove_file(&link_path).context("Failed to remove existing link")?;
    }

    // Create symlink
    #[cfg(unix)]
    std::os::unix::fs::symlink(cache_path, &link_path).context("Failed to create symlink")?;

    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(cache_path, &link_path)
        .context("Failed to create symlink")?;

    println!(
        "Created symlink: {} -> {}",
        link_path.display(),
        cache_path.display()
    );

    Ok(())
}

/// Handle the add command
pub async fn handle_add(package_name: &str, requirement: Option<&str>) -> Result<()> {
    // Get registry URL
    let registry_url = get_registry_url()?;

    // Fetch available versions
    println!("Fetching versions for {}...", package_name);
    let registry_versions = fetch_versions(package_name, &registry_url)
        .await
        .context("Failed to fetch package versions")?;

    if registry_versions.is_empty() {
        return Err(anyhow!("Package {} not found in registry", package_name));
    }

    // Convert to internal VersionInfo
    let versions: Vec<VersionInfo> = registry_versions.into_iter().map(|v| v.into()).collect();

    // Resolve version
    let version_info =
        resolve_version(&versions, requirement).context("Failed to resolve version")?;

    println!("Resolved to version: {}", version_info.version);

    // Get cache directory
    let cache_dir = get_cache_dir()?;

    // Download package
    println!("Downloading {}@{}...", package_name, version_info.version);
    let package_path = download_package(
        package_name,
        &version_info.version,
        &registry_url,
        &cache_dir,
    )
    .await?;

    // Update manifest
    println!("Updating mmmpm.toml...");
    update_manifest(package_name, &version_info.version, requirement)?;

    // Update lock file
    println!("Updating mmmpm.lock...");
    update_lock_file(package_name, &version_info.version, &version_info.checksum)?;

    // Create symlink
    println!("Creating symlink...");
    create_symlink(package_name, &package_path)?;

    println!(
        "Successfully added {}@{} to dependencies",
        package_name, version_info.version
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_semver() {
        let version = parse_semver("1.2.3").unwrap();
        assert_eq!(version.major, 1);
        assert_eq!(version.minor, 2);
        assert_eq!(version.patch, 3);
    }

    #[test]
    fn test_parse_semver_invalid() {
        assert!(parse_semver("1.2").is_err());
        assert!(parse_semver("invalid").is_err());
    }

    #[test]
    fn test_parse_version_requirement_caret() {
        let req = parse_version_requirement("^1.2.3").unwrap();
        assert_eq!(req.operator, VersionOperator::Caret);
        assert_eq!(req.version.major, 1);
    }

    #[test]
    fn test_parse_version_requirement_gte() {
        let req = parse_version_requirement(">=2.0.0").unwrap();
        assert_eq!(req.operator, VersionOperator::GreaterEqual);
        assert_eq!(req.version.major, 2);
    }

    #[test]
    fn test_parse_version_requirement_no_operator() {
        let req = parse_version_requirement("1.0.0").unwrap();
        assert_eq!(req.operator, VersionOperator::Caret);
    }
}
