//! Playing a project with mimium

use crate::install::install_project;
use crate::project::{find_project_root, read_manifest, PACKAGES_DIR};
use anyhow::{anyhow, bail, Context, Result};
use std::env;
use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::Path;
use std::process::{Command, ExitStatus};

/// Environment variable that selects the mimium executable
const MIMIUM_CLI_ENV: &str = "MMMPM_MIMIUM_CLI";
/// Executable used when `MMMPM_MIMIUM_CLI` is not set
const DEFAULT_MIMIUM_CLI: &str = "mimium-cli";
/// Environment variable that mimium reads for additional library directories
const MIMIUM_LIB_PATH_ENV: &str = "MIMIUM_LIB_PATH";

/// Install the dependencies, then play `file` or the entry file of the project.
///
/// `mimium_args` are passed to mimium-cli unchanged.
pub fn handle_play(file: Option<&Path>, mimium_args: &[OsString]) -> Result<ExitStatus> {
    let project_root = find_project_root()?;
    let source = file.map_or_else(
        || read_manifest(&project_root).map(|m| project_root.join(m.entry_path())),
        |file| Ok(file.to_path_buf()),
    )?;
    if !source.is_file() {
        bail!("{} not found", source.display());
    }
    install_project(&project_root)?;

    let program = env::var_os(MIMIUM_CLI_ENV).unwrap_or_else(|| DEFAULT_MIMIUM_CLI.into());
    Command::new(&program)
        .args(mimium_args)
        .arg(&source)
        .env(MIMIUM_LIB_PATH_ENV, library_path(&project_root)?)
        .status()
        .map_err(|error| match error.kind() {
            ErrorKind::NotFound => anyhow!(
                "{} not found. Install mimium (https://mimium.org) or set {MIMIUM_CLI_ENV}",
                program.to_string_lossy()
            ),
            _ => anyhow!(error).context(format!("Failed to run {}", program.to_string_lossy())),
        })
}

/// `mmmpm_packages/` followed by the directories the user already configured.
fn library_path(project_root: &Path) -> Result<OsString> {
    let configured = env::var_os(MIMIUM_LIB_PATH_ENV).unwrap_or_default();
    let directories = std::iter::once(project_root.join(PACKAGES_DIR))
        .chain(env::split_paths(&configured).filter(|path| !path.as_os_str().is_empty()));
    env::join_paths(directories).context("Failed to build MIMIUM_LIB_PATH")
}
