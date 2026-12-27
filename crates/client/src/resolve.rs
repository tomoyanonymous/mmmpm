//! Dependency resolution
//!
//! mimium prefixes the functions of a module with the module name only, so two copies of a package
//! cannot be loaded together. Every package name therefore resolves to exactly one package.

use crate::project::{read_manifest, relative_path, ProjectError};
use mmmpm_common::{
    module_name, validate_package_name, Dependency, LockedPackage, PackageManifest,
    PackageNameError, PathDependency,
};
use semver::{Version, VersionReq};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Failure to select one package for every dependency of a project
#[derive(Debug, Error)]
pub enum ResolveError {
    #[error("Failed to resolve '{name}' required by '{required_by}'")]
    Dependency {
        name: String,
        required_by: String,
        source: Box<DependencyError>,
    },
    #[error("'{name}' required by '{required_by}' has the same name as this project")]
    SameNameAsProject { name: String, required_by: String },
    #[error(
        "Conflicting sources for '{name}': {} and {} (required by '{required_by}')",
        .known.display(),
        .found.display()
    )]
    ConflictingSources {
        name: String,
        known: PathBuf,
        found: PathBuf,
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

/// Package selected for a dependency
#[derive(Debug, Clone)]
pub struct ResolvedPackage {
    /// Manifest of the package
    pub manifest: PackageManifest,
    /// Canonical directory of the package
    pub root: PathBuf,
}

impl ResolvedPackage {
    /// Lock file entry of the package, for a project in `project_root`.
    pub fn to_locked(&self, project_root: &Path) -> LockedPackage {
        LockedPackage {
            name: self.manifest.name.clone(),
            version: self.manifest.version.clone(),
            source: format!("path+{}", relative_path(project_root, &self.root)),
        }
    }
}

/// Resolved packages by package name
pub type Resolution = BTreeMap<String, ResolvedPackage>;

/// Resolve the direct and transitive dependencies of the project in `project_root`.
pub fn resolve(
    project_root: &Path,
    manifest: &PackageManifest,
) -> Result<Resolution, ResolveError> {
    let resolution =
        resolve_dependencies(Resolution::new(), &manifest.name, project_root, manifest)?;
    check_module_names(&resolution)?;
    Ok(resolution)
}

fn resolve_dependencies(
    resolution: Resolution,
    project_name: &str,
    parent_root: &Path,
    parent: &PackageManifest,
) -> Result<Resolution, ResolveError> {
    parent
        .dependencies
        .iter()
        .try_fold(resolution, |resolution, (name, dependency)| {
            let package = load_dependency(name, dependency, parent_root).map_err(|source| {
                ResolveError::Dependency {
                    name: name.clone(),
                    required_by: parent.name.clone(),
                    source: Box::new(source),
                }
            })?;

            if name == project_name {
                return Err(ResolveError::SameNameAsProject {
                    name: name.clone(),
                    required_by: parent.name.clone(),
                });
            }
            match resolution.get(name) {
                Some(known) if known.root == package.root => Ok(resolution),
                Some(known) => Err(ResolveError::ConflictingSources {
                    name: name.clone(),
                    known: known.root.clone(),
                    found: package.root,
                    required_by: parent.name.clone(),
                }),
                None => {
                    let extended = resolution
                        .into_iter()
                        .chain([(name.clone(), package.clone())])
                        .collect();
                    resolve_dependencies(extended, project_name, &package.root, &package.manifest)
                }
            }
        })
}

fn load_dependency(
    name: &str,
    dependency: &Dependency,
    parent_root: &Path,
) -> Result<ResolvedPackage, DependencyError> {
    validate_package_name(name)?;
    let PathDependency { path, version } = match dependency {
        Dependency::Path(path_dependency) => path_dependency,
        Dependency::Registry(_) => return Err(DependencyError::RegistryUnsupported),
    };

    let directory = parent_root.join(path);
    let root = directory
        .canonicalize()
        .map_err(|source| DependencyError::DirectoryNotFound {
            path: directory,
            source,
        })?;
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

    Ok(ResolvedPackage { manifest, root })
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
