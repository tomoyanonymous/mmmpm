use crate::name::module_name;
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkId {
    pub author_pubkey: String,
    pub name: String,
}

/// Package type enum for mmmpm.toml
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PackageType {
    /// Reusable library package
    #[default]
    Library,
    /// Standalone work/composition
    Work,
}

impl std::fmt::Display for PackageType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PackageType::Library => write!(f, "library"),
            PackageType::Work => write!(f, "work"),
        }
    }
}

/// Dependency declared in the `[dependencies]` table of mmmpm.toml
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    untagged,
    expecting = "expected a version requirement such as \"^1.0\" or a table such as { path = \"../my-synth\" }"
)]
pub enum Dependency {
    /// Package from a registry: `name = "^1.0"`
    Registry(VersionReq),
    /// Package in a local directory: `name = { path = "../name" }`
    Path(PathDependency),
}

/// Dependency on a package in a local directory
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathDependency {
    /// Package directory, relative to the manifest that declares it
    pub path: PathBuf,
    /// Requirement that the version of the package in `path` has to satisfy
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<VersionReq>,
}

/// Package manifest structure for mmmpm.toml
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageManifest {
    /// Package identifier (lowercase, alphanumeric, hyphens, underscores)
    pub name: String,
    /// Human-readable title/display name (optional)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Semantic version
    pub version: Version,
    /// Author name
    pub author: String,
    /// Author email (optional)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author_email: Option<String>,
    /// License identifier (e.g., "MIT", "Apache-2.0")
    pub license: String,
    /// Project/repository URL (optional)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Package type (library or work)
    #[serde(rename = "type")]
    pub package_type: PackageType,
    /// File that dependents load, relative to the manifest (see [`PackageManifest::entry_path`])
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<PathBuf>,
    /// Dependencies by package name
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub dependencies: BTreeMap<String, Dependency>,
}

impl Default for PackageManifest {
    fn default() -> Self {
        PackageManifest {
            name: String::new(),
            title: None,
            version: Version::new(0, 1, 0),
            author: String::new(),
            author_email: None,
            license: "MIT".to_string(),
            url: None,
            package_type: PackageType::default(),
            entry: None,
            dependencies: BTreeMap::new(),
        }
    }
}

impl PackageManifest {
    /// Entry file relative to the manifest.
    ///
    /// Defaults to `<module name>.mmm` for a library and `main.mmm` for a work.
    pub fn entry_path(&self) -> PathBuf {
        self.entry
            .clone()
            .unwrap_or_else(|| match self.package_type {
                PackageType::Library => format!("{}.mmm", module_name(&self.name)).into(),
                PackageType::Work => "main.mmm".into(),
            })
    }
}

/// Version info from registry
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionInfo {
    pub version: Version,
    pub checksum: String,
    pub yanked: bool,
}

/// Registry response for available versions
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionsResponse {
    pub versions: Vec<VersionInfo>,
}

/// Format version written to mmmpm.lock
pub const LOCK_FORMAT_VERSION: u32 = 1;

/// Resolved package recorded in mmmpm.lock
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockedPackage {
    pub name: String,
    pub version: Version,
    /// Where the package comes from, e.g. `path+../my-synth` (relative to the lock file)
    pub source: String,
}

/// Package lock file (mmmpm.lock)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageLock {
    /// Format version of the lock file
    pub version: u32,
    /// Every direct and transitive dependency, sorted by name
    #[serde(rename = "package", skip_serializing_if = "Vec::is_empty", default)]
    pub packages: Vec<LockedPackage>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(extra: &str) -> Result<PackageManifest, toml::de::Error> {
        toml::from_str(&format!(
            "name = \"my-synth\"\nversion = \"0.1.0\"\nauthor = \"a\"\nlicense = \"MIT\"\n{extra}"
        ))
    }

    #[test]
    fn dependencies_accept_version_and_path() {
        let parsed =
            manifest("type = \"library\"\n[dependencies]\na = \"^1.0\"\nb = { path = \"../b\" }\n")
                .unwrap();
        assert_eq!(
            parsed.dependencies["a"],
            Dependency::Registry(VersionReq::parse("^1.0").unwrap())
        );
        assert_eq!(
            parsed.dependencies["b"],
            Dependency::Path(PathDependency {
                path: "../b".into(),
                version: None
            })
        );
    }

    #[test]
    fn unknown_dependency_key_is_rejected() {
        let error = manifest("type = \"library\"\n[dependencies]\nb = { pth = \"../b\" }\n")
            .unwrap_err()
            .to_string();
        assert!(error.contains("version requirement"), "{error}");
    }

    #[test]
    fn entry_defaults_depend_on_package_type() {
        let entry = |extra| manifest(extra).unwrap().entry_path();
        assert_eq!(entry("type = \"library\""), PathBuf::from("my_synth.mmm"));
        assert_eq!(entry("type = \"work\""), PathBuf::from("main.mmm"));
        assert_eq!(
            entry("type = \"library\"\nentry = \"src/lib.mmm\""),
            PathBuf::from("src/lib.mmm")
        );
    }
}
