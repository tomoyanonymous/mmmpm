//! Dependency resolution
//!
//! mimium prefixes the functions of a module with the module name only, so two copies of a package
//! cannot be loaded together. Every package name therefore resolves to exactly one package.

use crate::fetch::{fetch, FetchError, FetchedPackage};
use crate::git::{checkout, resolve_tag, validate_url, GitError};
use crate::mimium::{Mimium, MimiumError, OtherMimium};
use crate::plugin::{local_plugin, PluginError};
use crate::project::{read_lock, read_manifest, relative_path, ProjectError};
use crate::registry::{Registry, RegistryError};
use crate::solve::Requirement;
use mmmpm_common::{
    module_name, validate_package_name, Dependency, GitDependency, GitReference, GitReferenceError,
    LockedPackage, PackageLock, PackageManifest, PackageNameError, PathDependency, RegistryPin,
    REGISTRY_SOURCE_PREFIX,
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
    #[error(transparent)]
    Registry(#[from] RegistryError),
    #[error(transparent)]
    Fetch(#[from] Box<FetchError>),
    #[error("Failed to find out which version of mimium is installed")]
    Mimium(#[from] MimiumError),
    #[error(transparent)]
    OtherMimium(#[from] Box<OtherMimium>),
    #[error("Failed to select a native plugin of '{name}'")]
    Plugin { name: String, source: PluginError },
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
    /// Release in a registry
    Registry(RegistrySource),
}

/// Release in a registry
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistrySource {
    /// URL of the registry
    pub url: String,
    pub pin: RegistryPin,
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
            Self::Registry(registry) => write!(f, "{}", registry.url),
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
    /// Canonical path of the native plugin for this system, if the package has plugins
    pub plugin: Option<PathBuf>,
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
            PackageSource::Path(_) | PackageSource::Registry(_) => None,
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
        let (source, commit, pin) = match &self.source {
            PackageSource::Path(root) => (
                format!("path+{}", relative_path(project_root, root)),
                None,
                None,
            ),
            PackageSource::Git(git) => (git.locked_name(), Some(git.commit.clone()), None),
            PackageSource::Registry(registry) => (
                format!("{REGISTRY_SOURCE_PREFIX}{}", registry.url),
                None,
                Some(registry.pin),
            ),
        };
        LockedPackage {
            name: self.manifest.name.clone(),
            version: self.manifest.version.clone(),
            source,
            other_sources: self.other_sources.clone(),
            commit,
            subdirectory: self.subdirectory(),
            pin,
        }
    }
}

/// Packages for which newer versions are looked up, whatever the lock file says
#[derive(Debug, Clone, Copy)]
pub enum Unlocked<'a> {
    Nothing,
    Packages(&'a [&'a str]),
    Everything,
}

impl Unlocked<'_> {
    pub fn contains(&self, name: &str) -> bool {
        match self {
            Self::Nothing => false,
            Self::Packages(names) => names.contains(&name),
            Self::Everything => true,
        }
    }

    /// Names of the packages, unless all are unlocked
    pub fn names(&self) -> BTreeSet<String> {
        match self {
            Self::Nothing | Self::Everything => BTreeSet::new(),
            Self::Packages(names) => names.iter().map(|name| name.to_string()).collect(),
        }
    }
}

/// Lock file without the commits of the git packages that are unlocked.
///
/// Packages from one repository share its commit, so they are unlocked together. Packages from a
/// registry stay, because their owners are still checked.
fn unlock_commits(lock: PackageLock, unlocked: Unlocked) -> PackageLock {
    let sources = |package: &LockedPackage| {
        std::iter::once(package.source.clone())
            .chain(package.other_sources.iter().cloned())
            .collect::<BTreeSet<_>>()
    };
    let released: BTreeSet<String> = lock
        .packages
        .iter()
        .filter(|package| package.commit.is_some() && unlocked.contains(&package.name))
        .flat_map(sources)
        .collect();
    PackageLock {
        packages: lock
            .packages
            .into_iter()
            .filter(|package| sources(package).is_disjoint(&released))
            .collect(),
        ..lock
    }
}

/// Resolved packages by package name
pub type Resolution = BTreeMap<String, ResolvedPackage>;

/// Packages found so far, and what they need from the registry
#[derive(Debug, Default)]
struct Found {
    packages: Resolution,
    requirements: Vec<Requirement>,
}

/// Resolve the direct and transitive dependencies of the project in `project_root`.
///
/// Tags and versions stay as recorded in the lock file while they fit the manifest. `registry`
/// selects the registry of a project that does not use one yet. The packages in `unlocked` get the
/// newest versions from the registry, and the commits to which their git tags point now.
pub async fn resolve(
    project_root: &Path,
    manifest: &PackageManifest,
    registry: Option<&str>,
    unlocked: Unlocked<'_>,
) -> Result<Resolution, ResolveError> {
    let project = ResolvedPackage {
        manifest: manifest.clone(),
        root: project_root.to_path_buf(),
        source: PackageSource::Path(project_root.to_path_buf()),
        other_sources: BTreeSet::new(),
        plugin: None,
    };
    let mimium = Mimium::select();
    check_mimium(manifest, &mimium)?;
    let lock = unlock_commits(read_lock(project_root)?, unlocked);
    let found = resolve_dependencies(Found::default(), &manifest.name, &project, &lock)?;
    let found = Found {
        packages: check_local_packages(found.packages, &mimium)?,
        ..found
    };
    let resolution = if found.requirements.is_empty() {
        found.packages
    } else {
        let registry = Registry::for_project(registry, &lock)?;
        resolve_registry_packages(found, &manifest.name, &registry, &lock, unlocked, &mimium)
            .await?
    };
    check_module_names(&manifest.name, &resolution)?;
    Ok(resolution)
}

/// Stop if the installed mimium is not one that the package needs.
fn check_mimium(manifest: &PackageManifest, mimium: &Mimium) -> Result<(), ResolveError> {
    let required = manifest.mimium_req.as_ref();
    Ok(mimium.check_version(&manifest.name, &manifest.version, required)??)
}

/// Select the plugins of packages in directories, and check which mimium they need.
fn check_local_packages(packages: Resolution, mimium: &Mimium) -> Result<Resolution, ResolveError> {
    packages
        .into_iter()
        .map(|(name, package)| {
            let manifest = &package.manifest;
            check_mimium(manifest, mimium)?;
            let plugin = local_plugin(
                &package.root,
                &name,
                &manifest.version,
                manifest.plugin.as_ref(),
                mimium,
            )
            .map_err(|source| ResolveError::Plugin {
                name: name.clone(),
                source: match (source, &package.source) {
                    (PluginError::Missing(file), PackageSource::Git(_)) => {
                        PluginError::NotCommitted(file)
                    }
                    (source, _) => source,
                },
            })?;
            Ok((name, ResolvedPackage { plugin, ..package }))
        })
        .collect()
}

/// Add the packages from the registry, which can only depend on packages in the same registry.
async fn resolve_registry_packages(
    found: Found,
    project_name: &str,
    registry: &Registry,
    lock: &PackageLock,
    unlocked: Unlocked<'_>,
    mimium: &Mimium,
) -> Result<Resolution, ResolveError> {
    let reserved = found
        .packages
        .iter()
        .map(|(name, package)| (module_name(name), package.location()))
        .chain([(module_name(project_name), "this project".to_string())])
        .collect();
    let fetched = fetch(
        registry,
        lock,
        unlocked,
        &found.requirements,
        reserved,
        mimium,
    )
    .await
    .map_err(Box::new)?;
    let fetched = fetched
        .into_iter()
        .map(|(name, package)| (name, from_registry(package, registry)));
    Ok(found.packages.into_iter().chain(fetched).collect())
}

fn from_registry(package: FetchedPackage, registry: &Registry) -> ResolvedPackage {
    ResolvedPackage {
        manifest: package.manifest,
        root: package.root,
        source: PackageSource::Registry(RegistrySource {
            url: registry.url().to_string(),
            pin: RegistryPin {
                release: package.release,
                owner: package.owner,
            },
        }),
        other_sources: BTreeSet::new(),
        plugin: package.plugin,
    }
}

fn resolve_dependencies(
    found: Found,
    project_name: &str,
    parent: &ResolvedPackage,
    lock: &PackageLock,
) -> Result<Found, ResolveError> {
    let required_by = &parent.manifest.name;
    parent
        .manifest
        .dependencies
        .iter()
        .try_fold(found, |found, (name, dependency)| {
            let failed = |source| ResolveError::Dependency {
                name: name.clone(),
                required_by: required_by.clone(),
                source: Box::new(source),
            };
            let Found {
                packages,
                mut requirements,
            } = found;
            let local = match dependency {
                Dependency::Registry(version_req) => {
                    validate_package_name(name).map_err(|error| failed(error.into()))?;
                    requirements.push(Requirement {
                        name: name.clone(),
                        version_req: version_req.clone(),
                        required_by: required_by.clone(),
                    });
                    return Ok(Found {
                        packages,
                        requirements,
                    });
                }
                Dependency::Path(path) => LocalDependency::Path(path),
                Dependency::Git(git) => LocalDependency::Git(git),
            };
            let package = load_dependency(name, local, parent, lock).map_err(failed)?;

            if name == project_name {
                return Err(ResolveError::SameNameAsProject {
                    name: name.clone(),
                    required_by: required_by.clone(),
                });
            }
            match packages.get(name) {
                Some(known) if known.root == package.root => {
                    let merged = known.clone().with_source_of(&package);
                    Ok(Found {
                        packages: packages
                            .into_iter()
                            .chain([(name.clone(), merged)])
                            .collect(),
                        requirements,
                    })
                }
                Some(known) => Err(ResolveError::ConflictingSources {
                    name: name.clone(),
                    known: known.location(),
                    found: package.location(),
                    required_by: required_by.clone(),
                }),
                None => {
                    let extended = Found {
                        packages: packages
                            .into_iter()
                            .chain([(name.clone(), package.clone())])
                            .collect(),
                        requirements,
                    };
                    resolve_dependencies(extended, project_name, &package, lock)
                }
            }
        })
}

/// Dependency that does not come from the registry
enum LocalDependency<'a> {
    Path(&'a PathDependency),
    Git(&'a GitDependency),
}

fn load_dependency(
    name: &str,
    dependency: LocalDependency,
    parent: &ResolvedPackage,
    lock: &PackageLock,
) -> Result<ResolvedPackage, DependencyError> {
    validate_package_name(name)?;
    let (root, source, version) = match dependency {
        LocalDependency::Path(path) => {
            let (root, source) = locate_path(&path.path, parent)?;
            (root, source, &path.version)
        }
        LocalDependency::Git(git) => {
            let source = fetch_commit(git, lock)?;
            let root = source.checkout.clone();
            (root, PackageSource::Git(source), &git.version)
        }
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
        plugin: None,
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
        // Path dependencies of packages from a registry are never followed.
        PackageSource::Path(_) | PackageSource::Registry(_) => PackageSource::Path(root.clone()),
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

fn fetch_commit(
    dependency: &GitDependency,
    lock: &PackageLock,
) -> Result<GitSource, DependencyError> {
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
///
/// The project counts as well, since it cannot load a package that has its own module name.
fn check_module_names(project_name: &str, resolution: &Resolution) -> Result<(), ResolveError> {
    let project_name = project_name.to_string();
    std::iter::once(&project_name)
        .chain(resolution.keys())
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
