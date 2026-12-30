use crate::crypto::Digest;
use crate::name::module_name;
use semver::{Version, VersionReq};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use thiserror::Error;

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
    expecting = "expected a version requirement such as \"^1.0\" or a table such as { path = \"../my-synth\" } or { git = \"https://...\", tag = \"v1.0.0\" }"
)]
pub enum Dependency {
    /// Package from a registry: `name = "^1.0"`
    Registry(VersionReq),
    /// Package in a local directory: `name = { path = "../name" }`
    Path(PathDependency),
    /// Package in a git repository: `name = { git = "https://...", tag = "v1.0.0" }`
    Git(GitDependency),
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

/// Dependency on the package at the root of a git repository
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitDependency {
    /// URL of the repository, in any form that git accepts
    pub git: String,
    /// Tag to use. Excludes `rev`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// Full hash of the commit to use. Excludes `tag`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rev: Option<String>,
    /// Requirement that the version of the package has to satisfy
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<VersionReq>,
}

impl GitDependency {
    /// The one reference that the dependency declares.
    pub fn reference(&self) -> Result<GitReference, GitReferenceError> {
        match (&self.tag, &self.rev) {
            (Some(tag), None) => Ok(GitReference::Tag(tag.clone())),
            (None, Some(rev)) if is_commit_hash(rev) => {
                Ok(GitReference::Rev(rev.to_ascii_lowercase()))
            }
            (None, Some(rev)) => Err(GitReferenceError::IncompleteHash(rev.clone())),
            _ => Err(GitReferenceError::NotExactlyOne),
        }
    }
}

/// Reason why a git dependency does not select a commit
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum GitReferenceError {
    #[error("A git dependency needs either 'tag' or 'rev'")]
    NotExactlyOne,
    #[error("'rev' must be a full commit hash with {COMMIT_HASH_LENGTH} digits, not '{0}'")]
    IncompleteHash(String),
}

/// Reference that selects a commit in a git repository
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitReference {
    /// Tag name
    Tag(String),
    /// Full commit hash in lowercase
    Rev(String),
}

impl std::fmt::Display for GitReference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GitReference::Tag(tag) => write!(f, "tag={tag}"),
            GitReference::Rev(rev) => write!(f, "rev={rev}"),
        }
    }
}

/// Number of hexadecimal digits in a full commit hash
const COMMIT_HASH_LENGTH: usize = 40;

fn is_commit_hash(text: &str) -> bool {
    text.len() == COMMIT_HASH_LENGTH && text.chars().all(|c| c.is_ascii_hexdigit())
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
    /// Names of the people and generative models that made the package. The order has no meaning.
    pub authors: Vec<String>,
    /// One email address for questions about the package (optional)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contact_email: Option<String>,
    /// License identifier (e.g., "MIT", "Apache-2.0")
    pub license: String,
    /// License of the samples, if it differs from `license`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub samples_license: Option<String>,
    /// Project/repository URL (optional)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Package type (library or work)
    #[serde(rename = "type")]
    pub package_type: PackageType,
    /// File that dependents load, relative to the manifest (see [`PackageManifest::entry_path`])
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<PathBuf>,
    /// Versions of mimium with which the package works
    #[serde(rename = "mimium", skip_serializing_if = "Option::is_none")]
    pub mimium_req: Option<VersionReq>,
    /// Large files and directories, such as recordings, that are published beside the archive
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub assets: Vec<String>,
    /// Use of generative AI, if the authors declare it
    #[serde(
        default,
        deserialize_with = "strict_ai_use",
        skip_serializing_if = "Option::is_none"
    )]
    pub ai: Option<AiUse>,
    /// Dependencies by package name
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub dependencies: BTreeMap<String, Dependency>,
    /// Native plugin, built for each supported system
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin: Option<PluginConfig>,
}

/// Generative models that were used for a package, declared as `[ai]` in mmmpm.toml
///
/// `None` means that the authors do not say, and an empty list that they used no model.
/// Unknown fields are ignored in a release, so that later versions can add more kinds of content.
/// In mmmpm.toml they are errors, see [`strict_ai_use`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiUse {
    /// Models that wrote code
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<Vec<String>>,
    /// Models that made samples, such as recordings
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub samples: Option<Vec<String>>,
}

/// Read `[ai]` of mmmpm.toml, where an unknown field is a mistake.
///
/// Without this, a field of the package that is written below `[ai]` would get lost.
fn strict_ai_use<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<AiUse>, D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct StrictAiUse {
        code: Option<Vec<String>>,
        samples: Option<Vec<String>>,
    }
    let StrictAiUse { code, samples } = StrictAiUse::deserialize(deserializer)?;
    Ok(Some(AiUse { code, samples }))
}

/// Part of [`PluginConfig::dir`] that stands for the target triple of a system
pub const TARGET_PLACEHOLDER: &str = "{target}";

/// Native plugin declared as `[plugin]` in mmmpm.toml
///
/// The files are found by the usual names of shared libraries on each system.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginConfig {
    /// Name of the library, like `lib.name` of cargo
    pub name: String,
    /// Identifier of the plugin ABI, as printed by `mimium-cli --print-plugin-abi`
    pub abi: String,
    /// Directory of the library for each system, relative to the manifest and with `/` as
    /// separator. It contains [`TARGET_PLACEHOLDER`].
    #[serde(default = "default_plugin_dir")]
    pub dir: String,
}

fn default_plugin_dir() -> String {
    format!("plugins/{TARGET_PLACEHOLDER}")
}

impl Default for PackageManifest {
    fn default() -> Self {
        PackageManifest {
            name: String::new(),
            title: None,
            version: Version::new(0, 1, 0),
            authors: Vec::new(),
            contact_email: None,
            license: "MIT".to_string(),
            samples_license: None,
            url: None,
            package_type: PackageType::default(),
            entry: None,
            mimium_req: None,
            assets: Vec::new(),
            ai: None,
            dependencies: BTreeMap::new(),
            plugin: None,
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

/// Format version written to mmmpm.lock
pub const LOCK_FORMAT_VERSION: u32 = 1;

/// Resolved package recorded in mmmpm.lock
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockedPackage {
    pub name: String,
    pub version: Version,
    /// Where the package comes from: `path+../my-synth` (relative to the lock file),
    /// `git+https://example.com/my-synth.git?tag=v1.0.0` or `registry+https://example.com`
    pub source: String,
    /// Other git sources that dependencies use for the same commit, e.g. a second tag
    #[serde(skip_serializing_if = "BTreeSet::is_empty", default)]
    pub other_sources: BTreeSet<String>,
    /// Commit of a git source
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Directory of the package in the repository of a git source, if it is not the root
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subdirectory: Option<String>,
    /// Digests of a package from a registry
    #[serde(flatten)]
    pub pin: Option<RegistryPin>,
}

/// Digests that keep a package from a registry the same
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryPin {
    /// Digest of the signed release
    pub release: Digest,
    /// Digest of the name record that is the owner of the name
    pub owner: Digest,
}

/// Prefix of the source of packages from a registry in the lock file
pub const REGISTRY_SOURCE_PREFIX: &str = "registry+";

/// Package lock file (mmmpm.lock)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageLock {
    /// Format version of the lock file
    pub version: u32,
    /// Every direct and transitive dependency, sorted by name
    #[serde(rename = "package", skip_serializing_if = "Vec::is_empty", default)]
    pub packages: Vec<LockedPackage>,
}

impl PackageLock {
    /// URL of the registry from which the packages come. A project uses only one.
    pub fn registry(&self) -> Option<&str> {
        self.packages
            .iter()
            .find_map(|package| package.source.strip_prefix(REGISTRY_SOURCE_PREFIX))
    }

    /// Packages from a registry with their digests.
    pub fn registry_packages(&self) -> impl Iterator<Item = (&LockedPackage, &RegistryPin)> {
        self.packages
            .iter()
            .filter(|package| package.source.starts_with(REGISTRY_SOURCE_PREFIX))
            .filter_map(|package| package.pin.as_ref().map(|pin| (package, pin)))
    }

    /// Commit recorded for a git source.
    pub fn commit_of(&self, source: &str) -> Option<&str> {
        self.packages
            .iter()
            .filter(|package| package.source == source || package.other_sources.contains(source))
            .find_map(|package| package.commit.as_deref())
            .filter(|commit| is_commit_hash(commit))
    }
}

impl Default for PackageLock {
    fn default() -> Self {
        PackageLock {
            version: LOCK_FORMAT_VERSION,
            packages: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(extra: &str) -> Result<PackageManifest, toml::de::Error> {
        toml::from_str(&format!(
            "name = \"my-synth\"\nversion = \"0.1.0\"\nauthors = [\"a\"]\nlicense = \"MIT\"\n{extra}"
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
    fn git_dependency_needs_one_exact_reference() {
        let reference = |fields: &str| {
            let parsed = manifest(&format!(
                "type = \"library\"\n[dependencies]\nb = {{ git = \"u\"{fields} }}\n"
            ))
            .unwrap();
            match &parsed.dependencies["b"] {
                Dependency::Git(git) => git.reference(),
                other => panic!("{other:?}"),
            }
        };
        let hash = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(
            reference(", tag = \"v1\""),
            Ok(GitReference::Tag("v1".to_string()))
        );
        assert_eq!(
            reference(&format!(", rev = \"{}\"", hash.to_uppercase())),
            Ok(GitReference::Rev(hash.to_string()))
        );
        assert_eq!(reference(""), Err(GitReferenceError::NotExactlyOne));
        assert_eq!(
            reference(&format!(", tag = \"v1\", rev = \"{hash}\"")),
            Err(GitReferenceError::NotExactlyOne)
        );
        assert_eq!(
            reference(", rev = \"0123456\""),
            Err(GitReferenceError::IncompleteHash("0123456".to_string()))
        );
    }

    #[test]
    fn ai_use_distinguishes_none_from_undeclared() {
        let ai = |extra| manifest(&format!("type = \"work\"\n{extra}")).unwrap().ai;
        assert_eq!(ai(""), None);
        assert_eq!(
            ai("[ai]\ncode = [\"Some Model 1\"]\n"),
            Some(AiUse {
                code: Some(vec!["Some Model 1".to_string()]),
                samples: None
            })
        );
        assert_eq!(ai("[ai]\nsamples = []\n").unwrap().samples, Some(vec![]));
    }

    #[test]
    fn misplaced_field_in_ai_is_rejected() {
        let error = manifest("type = \"work\"\n[ai]\ncode = []\nassets = [\"samples\"]\n")
            .unwrap_err()
            .to_string();
        assert!(error.contains("unknown field `assets`"), "{error}");
        // A release from a later version can have more fields.
        let released: AiUse = serde_json::from_str(r#"{"code":[],"video":["a"]}"#).unwrap();
        assert_eq!(released.code, Some(vec![]));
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
