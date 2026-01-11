use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkId {
    pub author_pubkey: String,
    pub name: String,
}

/// Semantic version (e.g., "2.0.1")
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SemVer {
    /// Major version number
    pub major: u32,
    /// Minor version number
    pub minor: u32,
    /// Patch version number
    pub patch: u32,
}

impl SemVer {
    /// Create a new semantic version
    pub fn new(major: u32, minor: u32, patch: u32) -> Self {
        SemVer {
            major,
            minor,
            patch,
        }
    }
}

impl std::fmt::Display for SemVer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl Serialize for SemVer {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let s = format!("{}.{}.{}", self.major, self.minor, self.patch);
        serializer.serialize_str(&s)
    }
}

impl<'de> Deserialize<'de> for SemVer {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        let parts: Vec<&str> = s.split('.').collect();
        if parts.len() != 3 {
            return Err(serde::de::Error::custom("Invalid semantic version format"));
        }
        let major = parts[0].parse::<u32>().map_err(serde::de::Error::custom)?;
        let minor = parts[1].parse::<u32>().map_err(serde::de::Error::custom)?;
        let patch = parts[2].parse::<u32>().map_err(serde::de::Error::custom)?;
        Ok(SemVer {
            major,
            minor,
            patch,
        })
    }
}

/// Version requirement operator (e.g., "^", ">=", "=", "~")
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionOperator {
    /// Caret: compatible with version ("^2.0.1" means >=2.0.1 and <3.0.0)
    Caret,
    /// Greater than or equal (>=)
    GreaterEqual,
    /// Exactly equal (=)
    Equal,
    /// Greater than (>)
    Greater,
    /// Less than (<)
    Less,
    /// Less than or equal (<=)
    LessEqual,
    /// Tilde: compatible with minor version ("~2.0.1" means >=2.0.1 and <2.1.0)
    Tilde,
}

/// Semantic versioning requirement (e.g., "^2.0.1", ">=2.0.1", "=2.0.1")
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SemVerRequirement {
    /// Version operator (^, >=, =, etc.)
    pub operator: VersionOperator,
    /// Version
    pub version: SemVer,
}

impl SemVerRequirement {
    /// Create a new semantic version requirement
    pub fn new(operator: VersionOperator, version: SemVer) -> Self {
        SemVerRequirement { operator, version }
    }
}

impl std::fmt::Display for SemVerRequirement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let op_str = match self.operator {
            VersionOperator::Caret => "^",
            VersionOperator::GreaterEqual => ">=",
            VersionOperator::Equal => "=",
            VersionOperator::Greater => ">",
            VersionOperator::Less => "<",
            VersionOperator::LessEqual => "<=",
            VersionOperator::Tilde => "~",
        };
        write!(f, "{}{}", op_str, self.version)
    }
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

/// Package manifest structure for mmmpm.toml
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageManifest {
    /// Package identifier (lowercase, alphanumeric, hyphens, underscores)
    pub name: String,
    /// Human-readable title/display name (optional)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Semantic version
    pub version: SemVer,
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
    /// Dependencies with semantic version requirements
    /// Format: "package-name" = { operator = "^", version = "1.0.0" }
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub dependencies: BTreeMap<String, SemVerRequirement>,
}

impl Default for PackageManifest {
    fn default() -> Self {
        PackageManifest {
            name: String::new(),
            title: None,
            version: SemVer::new(0, 1, 0),
            author: String::new(),
            author_email: None,
            license: "MIT".to_string(),
            url: None,
            package_type: PackageType::default(),
            dependencies: BTreeMap::new(),
        }
    }
}

/// Version info from registry
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionInfo {
    pub version: SemVer,
    pub checksum: String,
    pub yanked: bool,
}

/// Registry response for available versions
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionsResponse {
    pub versions: Vec<VersionInfo>,
}

/// Lock file entry for resolved dependencies
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockEntry {
    pub version: SemVer,
    pub checksum: String,
}

/// Package lock file (mmmpm.lock)
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PackageLock {
    pub dependencies: BTreeMap<String, LockEntry>,
}
