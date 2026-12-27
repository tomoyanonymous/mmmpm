//! Dependency resolution
//!
//! mimium prefixes the functions of a module with the module name only, so two copies of a package
//! cannot be loaded together. Every package name therefore resolves to exactly one package.

use crate::project::{read_manifest, relative_path};
use anyhow::{bail, Context, Result};
use mmmpm_common::{
    module_name, validate_package_name, Dependency, LockedPackage, PackageManifest, PathDependency,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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
pub fn resolve(project_root: &Path, manifest: &PackageManifest) -> Result<Resolution> {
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
) -> Result<Resolution> {
    parent
        .dependencies
        .iter()
        .try_fold(resolution, |resolution, (name, dependency)| {
            let package = load_dependency(name, dependency, parent_root).with_context(|| {
                format!("Failed to resolve '{name}' required by '{}'", parent.name)
            })?;

            if name == project_name {
                bail!(
                    "'{name}' required by '{}' has the same name as this project",
                    parent.name
                );
            }
            match resolution.get(name) {
                Some(known) if known.root == package.root => Ok(resolution),
                Some(known) => bail!(
                    "Conflicting sources for '{name}': {} and {} (required by '{}')",
                    known.root.display(),
                    package.root.display(),
                    parent.name
                ),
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
) -> Result<ResolvedPackage> {
    validate_package_name(name)?;
    let PathDependency { path, version } = match dependency {
        Dependency::Path(path_dependency) => path_dependency,
        Dependency::Registry(_) => {
            bail!("Registry dependencies are not supported yet. Use {{ path = \"...\" }} instead")
        }
    };

    let directory = parent_root.join(path);
    let root = directory
        .canonicalize()
        .with_context(|| format!("Package directory {} not found", directory.display()))?;
    let manifest = read_manifest(&root)?;

    if manifest.name != name {
        bail!(
            "The package in {} is named '{}', not '{name}'",
            root.display(),
            manifest.name
        );
    }
    if let Some(requirement) = version.as_ref().filter(|v| !v.matches(&manifest.version)) {
        bail!(
            "Version {} does not satisfy '{requirement}'",
            manifest.version
        );
    }

    Ok(ResolvedPackage { manifest, root })
}

/// Reject packages such as `my-synth` and `my_synth`, which share one mimium module name.
fn check_module_names(resolution: &Resolution) -> Result<()> {
    resolution
        .keys()
        .try_fold(BTreeMap::new(), |modules, name| {
            let module = module_name(name);
            match modules.get(&module) {
                Some(other) => {
                    bail!("Packages '{other}' and '{name}' both use the module name '{module}'")
                }
                None => Ok(modules.into_iter().chain([(module, name)]).collect()),
            }
        })
        .map(|_: BTreeMap<String, &String>| ())
}
