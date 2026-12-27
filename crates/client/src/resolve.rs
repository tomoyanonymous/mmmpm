//! Dependency resolution
//!
//! mimium prefixes the functions of a module with the module name only, so two copies of a package
//! cannot be loaded together. Every package name therefore resolves to exactly one package.

use crate::git::{checkout, resolve_tag, validate_url, GitError};
use crate::project::{read_lock, read_manifest, relative_path, ProjectError};
use mmmpm_common::{
    module_name, validate_package_name, Dependency, GitDependency, GitReference, GitReferenceError,
    LockedPackage, PackageLock, PackageManifest, PackageNameError,
};
use semver::{Version, VersionReq};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Failure to select one package for every dependency of a project
#[derive(Debug, Error)]
pub enum ResolveError {
    #[error(transparent)]
    Lock(#[from] ProjectError),
    #[error("Failed to resolve '{name}' required by '{required_by}'")]
    Dependency {
        name: String,
        required_by: String,
        source: Box<DependencyError>,
    },
    #[error("'{name}' required by '{required_by}' has the same name as this project")]
    SameNameAsProject { name: String, required_by: String },
    #[error("Conflicting sources for '{name}': {known} and {found} (required by '{required_by}')")]
    ConflictingSources {
        name: String,
        known: String,
        found: String,
        required_by: String,
    },
    #[error("Packages '{first}' and '{second}' both use the module name '{module}'")]
    SharedModuleName {
        first: String,
        second: String,
        module: String,
    },
}

/// Failure to load the package of a single dependency
#[derive(Debug, Error)]
pub enum DependencyError {
    #[error(transparent)]
    Name(#[from] PackageNameError),
    #[error("Registry dependencies are not supported yet. Use {{ path = \"...\" }} instead")]
    RegistryUnsupported,
    #[error("Package directory {} not found", .path.display())]
    DirectoryNotFound { path: PathBuf, source: io::Error },
    #[error("Package directory {} is outside of the git repository {url}", .path.display())]
    OutsideRepository { path: PathBuf, url: String },
    #[error(transparent)]
    GitReference(#[from] GitReferenceError),
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    Manifest(#[from] ProjectError),
    #[error("The package in {} is named '{actual}', not '{expected}'", .root.display())]
    NameMismatch {
        root: PathBuf,
        actual: String,
        expected: String,
    },
    #[error("Version {version} does not satisfy '{requirement}'")]
    VersionMismatch {
        version: Version,
        requirement: VersionReq,
    },
}

/// Where a resolved package comes from
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageSource {
    /// Canonical local directory
    Path(PathBuf),
    /// Commit in a git repository
    Git(GitSource),
}

/// Commit in a git repository
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitSource {
    /// URL of the repository
    pub url: String,
    /// Reference in the manifest that selected the commit
    pub reference: GitReference,
    /// Full commit hash
    pub commit: String,
    /// Canonical directory with the files of the commit
    pub checkout: PathBuf,
}

impl GitSource {
    /// Name of the source in the lock file
    fn locked_name(&self) -> String {
        locked_git_source(&self.url, &self.reference)
    }
}

fn locked_git_source(url: &str, reference: &GitReference) -> String {
    format!("git+{url}?{reference}")
}

impl fmt::Display for PackageSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Path(root) => write!(f, "{}", root.display()),
            Self::Git(git) => write!(f, "{}?{}#{}", git.url, git.reference, git.commit),
        }
    }
}

/// Package selected for a dependency
#[derive(Debug, Clone)]
pub struct ResolvedPackage {
    /// Manifest of the package
    pub manifest: PackageManifest,
    /// Canonical directory of the package
    pub root: PathBuf,
    /// Where the package comes from
    pub source: PackageSource,
    /// Names in the lock file of other git sources that select the same commit
    pub other_sources: BTreeSet<String>,
}

impl ResolvedPackage {
    /// Source of the package, with its directory if it is not the root of a git repository.
    pub fn location(&self) -> String {
        match self.subdirectory() {
            Some(directory) => format!("{} in {directory}", self.source),
            None => self.source.to_string(),
        }
    }

    fn subdirectory(&self) -> Option<String> {
        match &self.source {
            PackageSource::Path(_) => None,
            PackageSource::Git(git) => {
                Some(relative_path(&git.checkout, &self.root)).filter(|path| path != ".")
            }
        }
    }

    /// Remember the source of `other`, which is the same package.
    fn with_source_of(self, other: &ResolvedPackage) -> Self {
        match &other.source {
            PackageSource::Git(git) if self.source != other.source => Self {
                other_sources: self
                    .other_sources
                    .into_iter()
                    .chain([git.locked_name()])
                    .collect(),
                ..self
            },
            _ => self,
        }
    }

    /// Lock file entry of the package, for a project in `project_root`.
    pub fn to_locked(&self, project_root: &Path) -> LockedPackage {
        let (source, commit) = match &self.source {
            PackageSource::Path(root) => {
                (format!("path+{}", relative_path(project_root, root)), None)
            }
            PackageSource::Git(git) => (git.locked_name(), Some(git.commit.clone())),
        };
        LockedPackage {
            name: self.manifest.name.clone(),
            version: self.manifest.version.clone(),
            source,
            other_sources: self.other_sources.clone(),
            commit,
            subdirectory: self.subdirectory(),
        }
    }
}

/// Resolved packages by package name
pub type Resolution = BTreeMap<String, ResolvedPackage>;

/// Resolve the direct and transitive dependencies of the project in `project_root`.
///
/// A tag keeps the commit recorded in the lock file, even if it was moved in its repository.
pub fn resolve(
    project_root: &Path,
    manifest: &PackageManifest,
) -> Result<Resolution, ResolveError> {
    let project = ResolvedPackage {
        manifest: manifest.clone(),
        root: project_root.to_path_buf(),
        source: PackageSource::Path(project_root.to_path_buf()),
        other_sources: BTreeSet::new(),
    };
    let lock = read_lock(project_root)?;
    let resolution = resolve_dependencies(Resolution::new(), &manifest.name, &project, &lock)?;
    check_module_names(&resolution)?;
    Ok(resolution)
}

fn resolve_dependencies(
    resolution: Resolution,
    project_name: &str,
    parent: &ResolvedPackage,
    lock: &PackageLock,
) -> Result<Resolution, ResolveError> {
    let required_by = &parent.manifest.name;
    parent
        .manifest
        .dependencies
        .iter()
        .try_fold(resolution, |resolution, (name, dependency)| {
            let package = load_dependency(name, dependency, parent, lock).map_err(|source| {
                ResolveError::Dependency {
                    name: name.clone(),
                    required_by: required_by.clone(),
                    source: Box::new(source),
                }
            })?;

            if name == project_name {
                return Err(ResolveError::SameNameAsProject {
                    name: name.clone(),
                    required_by: required_by.clone(),
                });
            }
            match resolution.get(name) {
                Some(known) if known.root == package.root => {
                    let merged = known.clone().with_source_of(&package);
                    Ok(resolution
                        .into_iter()
                        .chain([(name.clone(), merged)])
                        .collect())
                }
                Some(known) => Err(ResolveError::ConflictingSources {
                    name: name.clone(),
                    known: known.location(),
                    found: package.location(),
                    required_by: required_by.clone(),
                }),
                None => {
                    let extended = resolution
                        .into_iter()
                        .chain([(name.clone(), package.clone())])
                        .collect();
                    resolve_dependencies(extended, project_name, &package, lock)
                }
            }
        })
}

fn load_dependency(
    name: &str,
    dependency: &Dependency,
    parent: &ResolvedPackage,
    lock: &PackageLock,
) -> Result<ResolvedPackage, DependencyError> {
    validate_package_name(name)?;
    let (root, source, version) = match dependency {
        Dependency::Path(path) => {
            let (root, source) = locate_path(&path.path, parent)?;
            (root, source, &path.version)
        }
        Dependency::Git(git) => {
            let source = fetch(git, lock)?;
            let root = source.checkout.clone();
            (root, PackageSource::Git(source), &git.version)
        }
        Dependency::Registry(_) => return Err(DependencyError::RegistryUnsupported),
    };
    let manifest = read_manifest(&root)?;

    if manifest.name != name {
        return Err(DependencyError::NameMismatch {
            root,
            actual: manifest.name,
            expected: name.to_string(),
        });
    }
    if let Some(requirement) = version.as_ref().filter(|v| !v.matches(&manifest.version)) {
        return Err(DependencyError::VersionMismatch {
            version: manifest.version,
            requirement: requirement.clone(),
        });
    }

    Ok(ResolvedPackage {
        manifest,
        root,
        source,
        other_sources: BTreeSet::new(),
    })
}

/// Directory of a path dependency. In a git repository, it belongs to the same commit.
fn locate_path(
    path: &Path,
    parent: &ResolvedPackage,
) -> Result<(PathBuf, PackageSource), DependencyError> {
    let directory = parent.root.join(path);
    let root = directory
        .canonicalize()
        .map_err(|source| DependencyError::DirectoryNotFound {
            path: directory,
            source,
        })?;
    let source = match &parent.source {
        PackageSource::Path(_) => PackageSource::Path(root.clone()),
        PackageSource::Git(git) if root.starts_with(&git.checkout) => parent.source.clone(),
        PackageSource::Git(git) => {
            return Err(DependencyError::OutsideRepository {
                path: path.to_path_buf(),
                url: git.url.clone(),
            })
        }
    };
    Ok((root, source))
}

fn fetch(dependency: &GitDependency, lock: &PackageLock) -> Result<GitSource, DependencyError> {
    let url = &dependency.git;
    validate_url(url)?;
    let reference = dependency.reference()?;
    let commit = match &reference {
        GitReference::Rev(rev) => rev.clone(),
        GitReference::Tag(tag) => lock
            .commit_of(&locked_git_source(url, &reference))
            .map_or_else(|| resolve_tag(url, tag), |commit| Ok(commit.to_string()))?,
    };
    let checkout = checkout(url, &commit)?;
    Ok(GitSource {
        url: url.clone(),
        reference,
        commit,
        checkout,
    })
}

/// Reject packages such as `my-synth` and `my_synth`, which share one mimium module name.
fn check_module_names(resolution: &Resolution) -> Result<(), ResolveError> {
    resolution
        .keys()
        .try_fold(BTreeMap::<String, &String>::new(), |modules, name| {
            let module = module_name(name);
            match modules.get(&module) {
                Some(other) => Err(ResolveError::SharedModuleName {
                    first: other.to_string(),
                    second: name.clone(),
                    module,
                }),
                None => Ok(modules.into_iter().chain([(module, name)]).collect()),
            }
        })
        .map(|_| ())
}
