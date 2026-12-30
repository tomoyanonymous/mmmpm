//! Native plugins of packages
//!
//! A plugin is a shared library that only works on one system and with one plugin ABI of mimium.
//! It runs with all rights of the user, so mmmpm asks before it uses a file for the first time.
//! See ADR-0007.

use crate::cache::{cache_dir, move_into_place, temporary_directory, CacheError};
use crate::error::{FileError, FileOperation};
use crate::install::symlink_file;
use crate::mimium::{Mimium, MimiumError};
use crate::prompt::{can_ask, confirm, printable};
use mmmpm_common::crypto::Digest;
use mmmpm_common::path::{validate_package_path, PackagePathError};
use mmmpm_common::{
    module_name, validate_package_name, PackageNameError, PluginConfig, TARGET_PLACEHOLDER,
};
use object::read::NameOrOrdinal;
use object::{Architecture, BinaryFormat, FileKind, Object, ObjectKind};
use semver::Version;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// System for which mmmpm was built, which is the one of the plugins to install
pub const HOST_TARGET: &str = env!("MMMPM_TARGET");

/// Functions that mimium needs in every plugin
pub const PLUGIN_FUNCTIONS: [&str; 5] = [
    "mimium_plugin_abi",
    "mimium_plugin_metadata",
    "mimium_plugin_create",
    "mimium_plugin_destroy",
    "mimium_plugin_free_buffer",
];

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
    #[error("The directory of the native plugin is not valid")]
    Path(#[from] PackagePathError),
    #[error("The name '{0}' of the native plugin can only contain letters, numbers, hyphens and underscores")]
    Name(String),
    #[error(transparent)]
    PackageName(#[from] PackageNameError),
    #[error("The ABI {0:?} of the native plugin is not valid. Use the text that 'mimium-cli --print-plugin-abi' prints")]
    Abi(String),
    #[error("The directory '{0}' of the native plugin has to contain '{TARGET_PLACEHOLDER}', which stands for the target triple of each system")]
    NoPlaceholder(String),
    #[error("The native plugin {} does not exist. Build it for this system first", .0.display())]
    Missing(PathBuf),
    #[error("The git repository of the package does not contain its native plugin {}. The author has to commit it, or publish the package in a registry", .0.display())]
    NotCommitted(PathBuf),
    #[error("The native plugin {} is outside of its package", .0.display())]
    Outside(PathBuf),
    #[error("mmmpm does not know the target '{found}' of a native plugin. It knows: {}", known_targets().collect::<Vec<_>>().join(", "))]
    UnknownTarget { found: String },
    #[error("{} is not a shared library", .path.display())]
    NotLibrary {
        path: PathBuf,
        source: object::Error,
    },
    #[error("{} is not a shared library for {target}", .path.display())]
    OtherTarget { path: PathBuf, target: String },
    #[error("{} contains libraries for several architectures. Build one file for each target, for example with 'lipo -thin'", .0.display())]
    Universal(PathBuf),
    #[error("{} does not export '{function}'. Build it as a plugin with a version of mimium that supports 'mimium-cli --print-plugin-abi'", .path.display())]
    MissingFunction {
        path: PathBuf,
        function: &'static str,
    },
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

/// Plugin for this system of a package in a local directory, if the package has one
///
/// `name` can come from a project that was not checked yet. It is shown in a question later, and
/// becomes part of a file name.
pub fn local_plugin(
    root: &Path,
    name: &str,
    version: &Version,
    config: Option<&PluginConfig>,
    mimium: &Mimium,
) -> Result<Option<PathBuf>, PluginError> {
    let Some(config) = config else {
        return Ok(None);
    };
    validate_package_name(name)?;
    let host = PluginSystem::host(mimium)?;
    let built = PluginSystem {
        target: host.target.clone(),
        abi: config.abi.clone(),
    };
    let path = library_path(config, &host.target)?;
    select(name, version, &host, [(built, ())])?;
    let file = root.join(&path);
    if !file.is_file() {
        return Err(PluginError::Missing(file));
    }
    inside_of(root, &file).map(Some)
}

/// Shared library that was built for one system
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltPlugin {
    pub target: &'static str,
    /// Path in the package, with `/` as separator
    pub path: String,
    /// Canonical path on this computer
    pub file: PathBuf,
}

/// Find the libraries of a package for all systems. There is at least one.
pub fn built_plugins(root: &Path, config: &PluginConfig) -> Result<Vec<BuiltPlugin>, PluginError> {
    refuse_unknown_targets(root, config)?;
    let paths = known_targets()
        .map(|target| Ok((target, library_path(config, target)?)))
        .collect::<Result<Vec<_>, PluginError>>()?;
    let plugins = paths
        .into_iter()
        .filter(|(_, path)| root.join(path).is_file())
        .map(|(target, path)| {
            let file = inside_of(root, &root.join(&path))?;
            Ok(BuiltPlugin { target, path, file })
        })
        .collect::<Result<Vec<_>, PluginError>>()?;
    if plugins.is_empty() {
        Err(PluginError::Missing(
            root.join(library_path(config, HOST_TARGET)?),
        ))
    } else {
        Ok(plugins)
    }
}

/// Target triples of the systems for which plugins can be published
pub fn known_targets() -> impl Iterator<Item = &'static str> {
    TARGETS.iter().map(|(target, ..)| *target)
}

/// Path of the library for a system in its package, such as
/// `plugins/aarch64-apple-darwin/libmy_synth.dylib`.
pub fn library_path(config: &PluginConfig, target: &str) -> Result<String, PluginError> {
    let is_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
    if config.name.is_empty() || !config.name.chars().all(is_name) {
        return Err(PluginError::Name(config.name.clone()));
    }
    if config.abi.is_empty() || !config.abi.chars().all(|c| c.is_ascii_graphic()) {
        return Err(PluginError::Abi(config.abi.clone()));
    }
    if !config.dir.contains(TARGET_PLACEHOLDER) {
        return Err(PluginError::NoPlaceholder(config.dir.clone()));
    }
    // Cargo replaces hyphens in the names of libraries, too.
    let name = config.name.replace('-', "_");
    let file = if target.contains("-windows-") {
        format!("{name}.dll")
    } else if target.contains("-apple-") {
        format!("lib{name}.dylib")
    } else {
        format!("lib{name}.so")
    };
    let directory = config.dir.replace(TARGET_PLACEHOLDER, target);
    let path = format!("{}/{file}", directory.trim_end_matches('/'));
    validate_package_path(&path)?;
    Ok(path)
}

/// Stop at a library in a directory with an unknown triple, such as `x86_64-linux`.
///
/// It would be left out otherwise, and a release cannot get it later.
fn refuse_unknown_targets(root: &Path, config: &PluginConfig) -> Result<(), PluginError> {
    let parent = config
        .dir
        .split('/')
        .take_while(|part| !part.contains(TARGET_PLACEHOLDER))
        .fold(root.to_path_buf(), |path, part| path.join(part));
    let names = match fs::read_dir(&parent) {
        // Without the directory, there are no libraries at all.
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        entries => entries
            .and_then(|entries| {
                entries
                    .map(|entry| entry.map(|entry| entry.file_name()))
                    .collect::<io::Result<Vec<_>>>()
            })
            .map_err(FileError::at(FileOperation::Read, &parent))?,
    };
    let (before, after) = config
        .dir
        .split('/')
        .find_map(|part| part.split_once(TARGET_PLACEHOLDER))
        .unwrap_or_default();
    names
        .iter()
        .filter_map(|name| name.to_str()?.strip_prefix(before)?.strip_suffix(after))
        .filter(|target| !known_targets().any(|known| known == *target))
        .find(|target| library_path(config, target).is_ok_and(|path| root.join(path).is_file()))
        .map_or(Ok(()), |target| {
            Err(PluginError::UnknownTarget {
                found: target.to_string(),
            })
        })
}

/// Canonical path of a file, which has to be inside of its package.
fn inside_of(root: &Path, path: &Path) -> Result<PathBuf, PluginError> {
    let canonical = |path: &Path| {
        path.canonicalize()
            .map_err(FileError::at(FileOperation::Read, path))
    };
    let file = canonical(path)?;
    if file.starts_with(canonical(root)?) {
        Ok(file)
    } else {
        Err(PluginError::Outside(path.to_path_buf()))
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
    if matches!(
        FileKind::parse(content.as_slice()).map_err(not_library)?,
        FileKind::MachOFat32 | FileKind::MachOFat64
    ) {
        return Err(PluginError::Universal(path.to_path_buf()));
    }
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
    let is_exported = |function: &str| {
        let function = function.as_bytes();
        exports.iter().any(|export| {
            matches!(export.name(), NameOrOrdinal::Name(name)
                if *name == *function || name.strip_prefix(b"_") == Some(function))
        })
    };
    PLUGIN_FUNCTIONS
        .into_iter()
        .find(|function| !is_exported(function))
        .map_or(Ok(()), |function| {
            Err(PluginError::MissingFunction {
                path: path.to_path_buf(),
                function,
            })
        })
}

/// Plugin that is about to be used
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsedPlugin {
    /// Name, version and source of the package
    pub package: String,
    /// Canonical path of the plugin
    pub file: PathBuf,
    /// Whether the file can change without a change of its path
    pub can_change: bool,
}

/// Make sure that the user allows all plugins, and remember the answer.
///
/// The answer belongs to the path of a file. A plugin from a registry has its digest in the path,
/// and one from git the commit, so a changed plugin needs a new answer. The files in a local
/// directory can change, like the program of a developer, and the question says so.
pub fn require_permission(plugins: &[UsedPlugin], allow: bool) -> Result<(), PluginError> {
    if plugins.is_empty() {
        return Ok(());
    }
    let store = dirs::home_dir()
        .map(|home| home.join(".mmmpm").join("allowed-plugins"))
        .ok_or(PluginError::HomeDirectory)?;
    let new: Vec<&UsedPlugin> = plugins
        .iter()
        .filter(|plugin| !permission_file(&store, plugin).is_file())
        .collect();
    if new.is_empty() {
        return Ok(());
    }
    if !allow {
        let packages = new.iter().map(|plugin| printable(&plugin.package));
        let refused = PluginError::NotAllowed(packages.collect::<Vec<_>>().join(", "));
        if !can_ask() {
            return Err(refused);
        }
        println!("These packages contain native plugins, which run with all your rights:");
        new.iter().for_each(|plugin| {
            println!(
                "  {}\n    {}",
                printable(&plugin.package),
                printable(&plugin.file.to_string_lossy())
            )
        });
        if new.iter().any(|plugin| plugin.can_change) {
            println!("mmmpm does not ask again when files in your own directories change, for example after 'git pull'.");
        }
        if !confirm("Do you trust their authors, and allow the plugins?")
            .map_err(PluginError::Prompt)?
        {
            return Err(refused);
        }
    }
    new.into_iter()
        .try_for_each(|plugin| allow_plugin(&store, plugin))
}

/// File that exists if the user allowed a plugin
///
/// With one file for each answer, processes that run at the same time do not lose answers.
fn permission_file(store: &Path, plugin: &UsedPlugin) -> PathBuf {
    store.join(Digest::of(plugin.file.as_os_str().as_encoded_bytes()).hex())
}

/// Remember that a plugin is allowed. The content of the file only tells people what it is for.
fn allow_plugin(store: &Path, plugin: &UsedPlugin) -> Result<(), PluginError> {
    fs::create_dir_all(store).map_err(FileError::at(FileOperation::Create, store))?;
    let file = permission_file(store, plugin);
    let content = format!("{}\n", printable(&plugin.file.to_string_lossy()));
    fs::write(&file, content).map_err(FileError::at(FileOperation::Write, &file))?;
    Ok(())
}

/// Directory with links to exactly these plugins, each with the name of its package.
///
/// mimium loads everything in it. It is therefore in the cache and not in the project, which can
/// come from a stranger together with other files.
pub fn plugin_directory(plugins: &[(&str, &Path)]) -> Result<PathBuf, PluginError> {
    link_plugins(&cache_dir()?.join("plugin-sets"), plugins)
}

/// Create the directory in `parent`. Its name depends on the content, so projects that play at the
/// same time do not change the directory of each other.
fn link_plugins(parent: &Path, plugins: &[(&str, &Path)]) -> Result<PathBuf, PluginError> {
    let links: Vec<(String, &Path)> = plugins
        .iter()
        .enumerate()
        .map(|(index, (package, file))| (link_name(index, package), *file))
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
    let target = parent.join(Digest::of(&content).hex());
    if !target.is_dir() {
        let temporary = temporary_directory(parent)?;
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

/// File name for the plugin of a package.
///
/// mimium only loads files that start with `libmimium_` and have the extension of the system. It
/// leaves out names of its own plugins such as `libmimium_guitools`, which a package can have as
/// well. A long package name is cut, because file names have at most 255 bytes.
fn link_name(index: usize, package: &str) -> String {
    let extension = std::env::consts::DLL_EXTENSION;
    format!(
        "libmimium_pkg{index}_{:.200}.{extension}",
        module_name(package)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env::consts::DLL_EXTENSION;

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

    fn config(name: &str, dir: &str) -> PluginConfig {
        PluginConfig {
            name: name.to_string(),
            abi: "1".to_string(),
            dir: dir.to_string(),
        }
    }

    fn write(path: PathBuf) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "").unwrap();
    }

    #[test]
    fn library_has_the_name_that_cargo_gives_it() {
        let path = |target| library_path(&config("my-synth", "target/{target}/release"), target);
        assert_eq!(
            path("x86_64-unknown-linux-gnu").unwrap(),
            "target/x86_64-unknown-linux-gnu/release/libmy_synth.so"
        );
        assert_eq!(
            path("aarch64-apple-darwin").unwrap(),
            "target/aarch64-apple-darwin/release/libmy_synth.dylib"
        );
        assert_eq!(
            path("x86_64-pc-windows-msvc").unwrap(),
            "target/x86_64-pc-windows-msvc/release/my_synth.dll"
        );
        let invalid = |name, dir| library_path(&config(name, dir), HOST_TARGET).unwrap_err();
        assert!(matches!(invalid("a/b", "{target}"), PluginError::Name(_)));
        assert!(matches!(invalid("a", "x"), PluginError::NoPlaceholder(_)));
        assert!(matches!(invalid("a", "../{target}"), PluginError::Path(_)));
        ["", "1 ", "a\n"].into_iter().for_each(|abi| {
            let config = PluginConfig {
                abi: abi.to_string(),
                ..config("a", "{target}")
            };
            let error = library_path(&config, HOST_TARGET).unwrap_err();
            assert!(matches!(error, PluginError::Abi(_)), "{abi:?}");
        });
    }

    #[test]
    fn libraries_are_found_for_all_systems() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let config = config("synth", "build/{target}/release");
        let find = || {
            built_plugins(root, &config)
                .map(|found| found.iter().map(|plugin| plugin.target).collect::<Vec<_>>())
        };
        assert!(matches!(find(), Err(PluginError::Missing(_))));
        write(root.join("build/x86_64-pc-windows-msvc/release/synth.dll"));
        write(root.join("build/aarch64-apple-darwin/release/libsynth.dylib"));
        // Other directories of cargo, and a library with the name of another system
        write(root.join("build/release/libsynth.so"));
        write(root.join("build/x86_64-apple-darwin/release/libsynth.so"));
        assert_eq!(
            find().unwrap(),
            ["aarch64-apple-darwin", "x86_64-pc-windows-msvc"]
        );
        write(root.join("build/x86_64-linux/release/libsynth.so"));
        assert!(
            matches!(find(), Err(PluginError::UnknownTarget { found }) if found == "x86_64-linux")
        );
    }

    #[cfg(unix)]
    #[test]
    fn plugin_stays_inside_of_its_package() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("package");
        let config = config("synth", "{target}");
        let path = root.join(library_path(&config, HOST_TARGET).unwrap());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        write(temp.path().join("other.so"));
        std::os::unix::fs::symlink(temp.path().join("other.so"), &path).unwrap();
        assert!(matches!(
            built_plugins(&root, &config),
            Err(PluginError::Outside(_))
        ));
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
        assert!(matches!(
            check_plugin(&std::env::current_exe().unwrap(), HOST_TARGET),
            Err(PluginError::OtherTarget { .. } | PluginError::MissingFunction { .. })
        ));
        // Header of a macOS library for two architectures
        let universal = temp.path().join("universal");
        fs::write(&universal, [0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 2].repeat(8)).unwrap();
        assert!(matches!(
            check_plugin(&universal, "aarch64-apple-darwin"),
            Err(PluginError::Universal(_))
        ));
    }

    /// Compile a library for this system that exports `functions`.
    fn build_library(path: &Path, functions: &[&str]) {
        let source = path.with_extension("rs");
        let code: String = functions
            .iter()
            .map(|name| format!("#[no_mangle] pub extern \"C\" fn {name}() {{}}\n"))
            .collect();
        fs::write(&source, code).unwrap();
        let status = std::process::Command::new("rustc")
            .args(["--crate-type=cdylib", "--crate-name=plugin", "-o"])
            .args([path, &source])
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn plugin_needs_all_functions_that_mimium_calls() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("plugin").with_extension(DLL_EXTENSION);
        build_library(&path, &PLUGIN_FUNCTIONS);
        check_plugin(&path, HOST_TARGET).unwrap();
        build_library(&path, &PLUGIN_FUNCTIONS[..4]);
        assert!(matches!(
            check_plugin(&path, HOST_TARGET),
            Err(PluginError::MissingFunction { function, .. }) if function == PLUGIN_FUNCTIONS[4]
        ));
    }

    #[test]
    fn directory_has_a_link_for_each_plugin() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("plugin");
        write(file.clone());
        let long = "a".repeat(251);
        let plugins = [("guitools", file.as_path()), (long.as_str(), &file)];
        let sets = temp.path().join("sets");
        let directory = link_plugins(&sets, &plugins).unwrap();
        assert_eq!(link_plugins(&sets, &plugins).unwrap(), directory);
        let mut names: Vec<String> = fs::read_dir(&directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names.len(), 2);
        assert_eq!(names[0], format!("libmimium_pkg0_guitools.{DLL_EXTENSION}"));
        assert_ne!(link_plugins(&sets, &plugins[..1]).unwrap(), directory);
    }

    #[test]
    fn permission_belongs_to_one_file() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("allowed");
        let plugin = |file: &str| UsedPlugin {
            package: "synth".to_string(),
            file: PathBuf::from(file),
            can_change: false,
        };
        allow_plugin(&store, &plugin("a")).unwrap();
        assert!(permission_file(&store, &plugin("a")).is_file());
        assert!(!permission_file(&store, &plugin("b")).is_file());
    }
}
