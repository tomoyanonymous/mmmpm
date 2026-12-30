//! Native plugins of packages
//!
//! A plugin is a shared library that only works on one system and with one plugin ABI of mimium.
//! It runs with all rights of the user, so mmmpm asks before it uses a file for the first time.
//! See ADR-0007.

use crate::cache::{cache_dir, move_into_place, temporary_directory, CacheError};
use crate::error::{FileError, FileOperation};
use crate::install::symlink_file;
use crate::mimium::{Mimium, MimiumError};
use crate::prompt::{can_ask, confirm};
use mmmpm_common::crypto::Digest;
use mmmpm_common::path::{validate_package_path, PackagePathError};
use mmmpm_common::{module_name, PluginFile};
use object::read::NameOrOrdinal;
use object::{Architecture, BinaryFormat, Object, ObjectKind};
use semver::Version;
use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// System for which mmmpm was built, which is the one of the plugins to install
pub const HOST_TARGET: &str = env!("MMMPM_TARGET");

/// Function that every plugin of mimium with an ABI identifier exports
const ABI_FUNCTION: &str = "mimium_plugin_abi";

/// Systems for which plugins can be published, with the format of their shared libraries
const TARGETS: [(&str, BinaryFormat, Architecture); 8] = [
    (
        "aarch64-apple-darwin",
        BinaryFormat::MachO,
        Architecture::Aarch64,
    ),
    (
        "aarch64-pc-windows-msvc",
        BinaryFormat::Pe,
        Architecture::Aarch64,
    ),
    (
        "aarch64-unknown-linux-gnu",
        BinaryFormat::Elf,
        Architecture::Aarch64,
    ),
    (
        "armv7-unknown-linux-gnueabihf",
        BinaryFormat::Elf,
        Architecture::Arm,
    ),
    (
        "x86_64-apple-darwin",
        BinaryFormat::MachO,
        Architecture::X86_64,
    ),
    (
        "x86_64-pc-windows-gnu",
        BinaryFormat::Pe,
        Architecture::X86_64,
    ),
    (
        "x86_64-pc-windows-msvc",
        BinaryFormat::Pe,
        Architecture::X86_64,
    ),
    (
        "x86_64-unknown-linux-gnu",
        BinaryFormat::Elf,
        Architecture::X86_64,
    ),
];

/// System and plugin ABI for which a plugin was built
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PluginSystem {
    /// Rust target triple
    pub target: String,
    /// Identifier of the ABI, as defined by mimium
    pub abi: String,
}

impl PluginSystem {
    /// This computer with the installed version of mimium.
    pub fn host(mimium: &Mimium) -> Result<Self, MimiumError> {
        Ok(Self {
            target: HOST_TARGET.to_string(),
            abi: mimium.plugin_abi()?.to_string(),
        })
    }
}

impl fmt::Display for PluginSystem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} with the plugin ABI '{}'", self.target, self.abi)
    }
}

/// Package without a plugin for this system
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("'{name}' {version} has no native plugin for {host}. It has plugins for: {}", .supported.iter().map(ToString::to_string).collect::<Vec<_>>().join(", "))]
pub struct UnsupportedSystem {
    pub name: String,
    pub version: Version,
    pub host: PluginSystem,
    pub supported: Vec<PluginSystem>,
}

/// Failure to use a native plugin
#[derive(Debug, Error)]
pub enum PluginError {
    #[error(transparent)]
    Mimium(#[from] MimiumError),
    #[error(transparent)]
    Unsupported(#[from] Box<UnsupportedSystem>),
    #[error("The file of a native plugin has an invalid path")]
    Path(#[from] PackagePathError),
    #[error("The native plugin {} does not exist. Build it first", .0.display())]
    Missing(PathBuf),
    #[error("The native plugin {} is outside of its package", .0.display())]
    Outside(PathBuf),
    #[error("mmmpm does not know the target '{found}' of a native plugin. It knows: {}", TARGETS.map(|(target, ..)| target).join(", "))]
    UnknownTarget { found: String },
    #[error("{} is not a shared library", .path.display())]
    NotLibrary {
        path: PathBuf,
        source: object::Error,
    },
    #[error("{} is not a shared library for {target}", .path.display())]
    OtherTarget { path: PathBuf, target: String },
    #[error("{} does not export '{ABI_FUNCTION}'. Build it as a plugin with a version of mimium that supports 'mimium-cli --print-plugin-abi'", .0.display())]
    NoAbiFunction(PathBuf),
    #[error("Native plugins run with all your rights, so mmmpm uses them only if you allow it. Without a terminal, use --allow-plugins. Not allowed yet: {0}")]
    NotAllowed(String),
    #[error("Failed to ask for permission")]
    Prompt(#[source] io::Error),
    #[error("Could not determine home directory")]
    HomeDirectory,
    #[error(transparent)]
    Cache(#[from] CacheError),
    #[error(transparent)]
    File(#[from] FileError),
    #[error("Failed to parse {}", .path.display())]
    ParseAllowed {
        path: PathBuf,
        source: serde_json::Error,
    },
}

/// Find the plugin for `host` among those of a package.
pub fn select<T>(
    name: &str,
    version: &Version,
    host: &PluginSystem,
    plugins: impl IntoIterator<Item = (PluginSystem, T)>,
) -> Result<T, Box<UnsupportedSystem>> {
    let (matching, others): (Vec<_>, Vec<_>) =
        plugins.into_iter().partition(|(system, _)| system == host);
    matching
        .into_iter()
        .next()
        .map(|(_, plugin)| plugin)
        .ok_or_else(|| {
            Box::new(UnsupportedSystem {
                name: name.to_string(),
                version: version.clone(),
                host: host.clone(),
                supported: others.into_iter().map(|(system, _)| system).collect(),
            })
        })
}

/// Plugin for this system of a package in a local directory, if the package has any plugins
pub fn local_plugin(
    root: &Path,
    name: &str,
    version: &Version,
    plugins: &[PluginFile],
    mimium: &Mimium,
) -> Result<Option<PathBuf>, PluginError> {
    if plugins.is_empty() {
        return Ok(None);
    }
    let systems = plugins.iter().map(|plugin| {
        let system = PluginSystem {
            target: plugin.target.clone(),
            abi: plugin.abi.clone(),
        };
        (system, plugin)
    });
    let plugin = select(name, version, &PluginSystem::host(mimium)?, systems)?;
    plugin_path(root, plugin).map(Some)
}

/// Canonical path of a plugin, which has to be a file inside of its package.
pub fn plugin_path(root: &Path, plugin: &PluginFile) -> Result<PathBuf, PluginError> {
    validate_package_path(&plugin.file)?;
    let path = root.join(&plugin.file);
    if !path.is_file() {
        return Err(PluginError::Missing(path));
    }
    let canonical = |path: &Path| {
        path.canonicalize()
            .map_err(FileError::at(FileOperation::Read, path))
    };
    let file = canonical(&path)?;
    if file.starts_with(canonical(root)?) {
        Ok(file)
    } else {
        Err(PluginError::Outside(path))
    }
}

/// Check that a file is a plugin for its target, because a release cannot be corrected.
///
/// This cannot tell whether the ABI is right, since only running the plugin would.
pub fn check_plugin(path: &Path, target: &str) -> Result<(), PluginError> {
    let (_, format, architecture) = TARGETS
        .iter()
        .find(|(known, ..)| *known == target)
        .ok_or_else(|| PluginError::UnknownTarget {
            found: target.to_string(),
        })?;
    let content = fs::read(path).map_err(FileError::at(FileOperation::Read, path))?;
    let not_library = |source| PluginError::NotLibrary {
        path: path.to_path_buf(),
        source,
    };
    let library = object::File::parse(content.as_slice()).map_err(not_library)?;
    if library.kind() != ObjectKind::Dynamic
        || library.format() != *format
        || library.architecture() != *architecture
    {
        return Err(PluginError::OtherTarget {
            path: path.to_path_buf(),
            target: target.to_string(),
        });
    }
    let exports = library
        .exports()
        .and_then(|exports| exports.collect::<Result<Vec<_>, _>>())
        .map_err(not_library)?;
    // Names in the format of macOS start with an additional underscore.
    let is_abi_function = |name: &[u8]| {
        let function = ABI_FUNCTION.as_bytes();
        name == function || name.strip_prefix(b"_") == Some(function)
    };
    if exports
        .iter()
        .any(|export| matches!(export.name(), NameOrOrdinal::Name(name) if is_abi_function(name)))
    {
        Ok(())
    } else {
        Err(PluginError::NoAbiFunction(path.to_path_buf()))
    }
}

/// Plugin that is about to be used
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsedPlugin {
    /// Name, version and source of the package
    pub package: String,
    /// Canonical path of the plugin
    pub file: PathBuf,
}

/// Make sure that the user allows all plugins, and remember the answer.
///
/// The answer belongs to the path of a file. A plugin from a registry has its digest in the path,
/// and one from git the commit, so a changed plugin needs a new answer. The files in a local
/// directory can change, like the program of a developer.
pub fn require_permission(plugins: &[UsedPlugin], allow: bool) -> Result<(), PluginError> {
    if plugins.is_empty() {
        return Ok(());
    }
    let store = dirs::home_dir()
        .map(|home| home.join(".mmmpm").join("allowed-plugins.json"))
        .ok_or(PluginError::HomeDirectory)?;
    let allowed = read_allowed(&store)?;
    let key = |plugin: &UsedPlugin| plugin.file.to_string_lossy().into_owned();
    let new: Vec<&UsedPlugin> = plugins
        .iter()
        .filter(|plugin| !allowed.contains(&key(plugin)))
        .collect();
    if new.is_empty() {
        return Ok(());
    }
    let packages = new
        .iter()
        .map(|plugin| plugin.package.as_str())
        .collect::<Vec<_>>();
    if !allow {
        let refused = || PluginError::NotAllowed(packages.join(", "));
        if !can_ask() {
            return Err(refused());
        }
        println!("These packages contain native plugins, which run with all your rights:");
        new.iter()
            .for_each(|plugin| println!("  {}\n    {}", plugin.package, plugin.file.display()));
        if !confirm("Do you trust their authors, and allow the plugins?")
            .map_err(PluginError::Prompt)?
        {
            return Err(refused());
        }
    }
    let allowed: BTreeSet<String> = allowed
        .into_iter()
        .chain(new.into_iter().map(key))
        .collect();
    write_allowed(&store, &allowed)
}

/// Directory with links to exactly these plugins, each with the name of its package.
///
/// mimium loads everything in it. It is therefore in the cache and not in the project, which can
/// come from a stranger together with other files. Its name depends on the content, so projects
/// that play at the same time do not change the directory of each other.
pub fn plugin_directory(plugins: &[(&str, &Path)]) -> Result<PathBuf, PluginError> {
    let links: Vec<(String, &Path)> = plugins
        .iter()
        .map(|(package, file)| {
            // mimium only loads files with this prefix and with the extension of the system.
            let extension = std::env::consts::DLL_EXTENSION;
            let name = format!("libmimium_{}.{extension}", module_name(package));
            (name, *file)
        })
        .collect();
    let content = links.iter().fold(Vec::new(), |mut content, (name, file)| {
        [name.as_bytes(), file.as_os_str().as_encoded_bytes()]
            .iter()
            .for_each(|part| {
                content.extend_from_slice(part);
                content.push(0);
            });
        content
    });
    let parent = cache_dir()?.join("plugin-sets");
    let target = parent.join(Digest::of(&content).hex());
    if !target.is_dir() {
        let temporary = temporary_directory(&parent)?;
        let complete = temporary.path().join("plugins");
        fs::create_dir(&complete).map_err(FileError::at(FileOperation::Create, &complete))?;
        links.iter().try_for_each(|(name, file)| {
            let link = complete.join(name);
            symlink_file(file, &link).map_err(FileError::at(FileOperation::Create, &link))
        })?;
        move_into_place(&complete, &target)?;
    }
    Ok(target)
}

fn read_allowed(store: &Path) -> Result<BTreeSet<String>, PluginError> {
    match fs::read(store) {
        Ok(json) => serde_json::from_slice(&json).map_err(|source| PluginError::ParseAllowed {
            path: store.to_path_buf(),
            source,
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(BTreeSet::new()),
        Err(error) => Err(FileError::at(FileOperation::Read, store)(error).into()),
    }
}

fn write_allowed(store: &Path, allowed: &BTreeSet<String>) -> Result<(), PluginError> {
    if let Some(directory) = store.parent() {
        fs::create_dir_all(directory).map_err(FileError::at(FileOperation::Create, directory))?;
    }
    let json = serde_json::to_vec_pretty(allowed).map_err(|source| PluginError::ParseAllowed {
        path: store.to_path_buf(),
        source,
    })?;
    fs::write(store, json).map_err(FileError::at(FileOperation::Write, store))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn system(target: &str, abi: &str) -> PluginSystem {
        PluginSystem {
            target: target.to_string(),
            abi: abi.to_string(),
        }
    }

    #[test]
    fn plugin_has_to_match_target_and_abi() {
        let plugins = [
            (system("x86_64-pc-windows-msvc", "1"), "a"),
            (system("aarch64-apple-darwin", "1"), "b"),
            (system("aarch64-apple-darwin", "2"), "c"),
        ];
        let select = |host| select("synth", &Version::new(1, 0, 0), &host, plugins.clone());
        assert_eq!(select(system("aarch64-apple-darwin", "2")), Ok("c"));
        let error = select(system("x86_64-pc-windows-msvc", "2")).unwrap_err();
        assert_eq!(error.supported.len(), 3);
        let message = error.to_string();
        assert!(message.contains("aarch64-apple-darwin"), "{message}");
    }

    #[test]
    fn plugin_stays_inside_of_its_package() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("package");
        fs::create_dir(&root).unwrap();
        fs::write(temp.path().join("other.so"), "").unwrap();
        let path = |file: &str| {
            let plugin = PluginFile {
                target: HOST_TARGET.to_string(),
                abi: "1".to_string(),
                file: file.to_string(),
            };
            plugin_path(&root, &plugin)
        };
        assert!(matches!(path("../other.so"), Err(PluginError::Path(_))));
        assert!(matches!(path("a.so"), Err(PluginError::Missing(_))));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("../other.so", root.join("link.so")).unwrap();
            assert!(matches!(path("link.so"), Err(PluginError::Outside(_))));
        }
    }

    #[test]
    fn published_plugin_has_to_be_a_library() {
        let temp = tempfile::tempdir().unwrap();
        let text = temp.path().join("text");
        fs::write(&text, "no library").unwrap();
        assert!(matches!(
            check_plugin(&text, "x86_64-unknown-linux-gnu"),
            Err(PluginError::NotLibrary { .. })
        ));
        assert!(matches!(
            check_plugin(&text, "x86_64-linux"),
            Err(PluginError::UnknownTarget { .. })
        ));
        // The running test is a program for this system, not a library.
        assert!(check_plugin(&std::env::current_exe().unwrap(), HOST_TARGET).is_err());
    }
}
