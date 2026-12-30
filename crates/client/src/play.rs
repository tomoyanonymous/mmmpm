//! Playing a project with mimium

use crate::install::{install_project, InstallError};
use crate::mimium::{Mimium, MimiumError};
use crate::mimium_install::{extended_library_path, MIMIUM_LIB_PATH_ENV};
use crate::plugin::{local_plugin, plugin_directory, require_permission, PluginError, UsedPlugin};
use crate::project::{find_project_root, read_manifest, ProjectError, PACKAGES_DIR};
use mmmpm_common::PackageManifest;
use std::env::JoinPathsError;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use thiserror::Error;

/// Failure to start playing a project
#[derive(Debug, Error)]
pub enum PlayError {
    #[error(transparent)]
    Project(#[from] ProjectError),
    #[error(transparent)]
    Install(#[from] InstallError),
    #[error("{} not found", .0.display())]
    SourceNotFound(PathBuf),
    #[error(transparent)]
    Mimium(#[from] MimiumError),
    #[error(transparent)]
    Plugin(#[from] PluginError),
    #[error("Failed to build {MIMIUM_LIB_PATH_ENV}")]
    LibraryPath(#[from] JoinPathsError),
}

/// Install the dependencies, then play `file` or the entry file of the project.
///
/// `mimium_args` are passed to mimium-cli unchanged. `allow_plugins` answers the question whether
/// native plugins can be used.
pub async fn handle_play(
    file: Option<&Path>,
    mimium_args: &[OsString],
    allow_plugins: bool,
) -> Result<ExitStatus, PlayError> {
    let project_root = find_project_root()?;
    let manifest = read_manifest(&project_root)?;
    let source = file.map_or_else(
        || project_root.join(manifest.entry_path()),
        Path::to_path_buf,
    );
    if !source.is_file() {
        return Err(PlayError::SourceNotFound(source));
    }
    let resolution = install_project(&project_root, None, allow_plugins).await?;

    let mimium = Mimium::select();
    let own = own_plugin(&project_root, &manifest, &mimium)?;
    require_permission(own.as_slice(), allow_plugins)?;
    let plugins: Vec<(&str, &Path)> = resolution
        .iter()
        .filter_map(|(name, package)| Some((name.as_str(), package.plugin.as_deref()?)))
        .chain(
            own.iter()
                .map(|plugin| (manifest.name.as_str(), plugin.file.as_path())),
        )
        .collect();
    let plugin_args = if plugins.is_empty() {
        Vec::new()
    } else {
        vec![
            OsString::from("--plugin-dir"),
            plugin_directory(&plugins)?.into(),
        ]
    };
    let library_path =
        extended_library_path(Some(&project_root.join(PACKAGES_DIR)), mimium.library())?;
    Ok(mimium.run(|command| {
        command
            .args(plugin_args)
            .args(mimium_args)
            .arg(&source)
            .env(MIMIUM_LIB_PATH_ENV, library_path)
    })?)
}

/// Plugin of the project itself, if it has any
fn own_plugin(
    project_root: &Path,
    manifest: &PackageManifest,
    mimium: &Mimium,
) -> Result<Option<UsedPlugin>, PluginError> {
    let file = local_plugin(
        project_root,
        &manifest.name,
        &manifest.version,
        manifest.plugin.as_ref(),
        mimium,
    )?;
    Ok(file.map(|file| UsedPlugin {
        package: format!("{} {} (this project)", manifest.name, manifest.version),
        file,
        can_change: true,
    }))
}
