//! The mimium executable

use crate::mimium_install::{InstalledMimium, NOT_INSTALLED_CODE};
use semver::{Prerelease, Version, VersionReq};
use std::cell::OnceCell;
use std::env;
use std::ffi::OsString;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use thiserror::Error;

/// Environment variable that selects the mimium executable
const MIMIUM_CLI_ENV: &str = "MMMPM_MIMIUM_CLI";
/// Executable used when `MMMPM_MIMIUM_CLI` is not set
const DEFAULT_MIMIUM_CLI: &str = "mimium-cli";

/// Failure to use mimium
#[derive(Debug, Error)]
pub enum MimiumError {
    #[error(
        "{program} not found. Install mimium with 'mmmpm mimium install' or set {MIMIUM_CLI_ENV}"
    )]
    NotFound { program: String },
    #[error("Failed to run {program}")]
    Run { program: String, source: io::Error },
    #[error("'{program} --print-plugin-abi' did not print one identifier ({status}). Packages with native plugins need mimium 4.2.0 or newer. {stderr}")]
    NoPluginAbi {
        program: String,
        status: ExitStatus,
        /// What the program reported
        stderr: String,
    },
    #[error("'{program} --version' did not print a version ({status}), but a package needs certain versions of mimium. {stderr}")]
    NoVersion {
        program: String,
        status: ExitStatus,
        /// What the program reported
        stderr: String,
    },
}

/// Package that does not work with the installed version of mimium
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("'{name}' {version} needs mimium {required}, but the installed version is {installed}")]
pub struct OtherMimium {
    pub name: String,
    pub version: Version,
    pub required: VersionReq,
    pub installed: Version,
}

/// Executable that plays projects
#[derive(Debug)]
pub struct Mimium {
    program: OsString,
    /// Whether the user selected the executable
    is_selected: bool,
    /// Standard library, if mimium does not find it by itself
    library: Option<PathBuf>,
    plugin_abi: OnceCell<String>,
    /// `None` inside if mimium is not installed
    version: OnceCell<Option<Version>>,
}

impl Mimium {
    /// Executable that the user selected, or else the one that mmmpm installed, or else the one in
    /// `PATH`.
    pub fn select() -> Self {
        let selected = env::var_os(MIMIUM_CLI_ENV);
        let is_selected = selected.is_some();
        let installed = InstalledMimium::find().filter(|_| !is_selected);
        let library = installed.as_ref().map(InstalledMimium::library);
        Self {
            is_selected,
            program: selected
                .or_else(|| installed.map(|installed| installed.program().into()))
                .unwrap_or_else(|| DEFAULT_MIMIUM_CLI.into()),
            library,
            plugin_abi: OnceCell::new(),
            version: OnceCell::new(),
        }
    }

    /// Directory of the standard library that has to be in `MIMIUM_LIB_PATH`.
    pub fn library(&self) -> Option<&Path> {
        self.library.as_deref()
    }

    /// Identifier of the plugins that this version of mimium can load.
    pub fn plugin_abi(&self) -> Result<&str, MimiumError> {
        if let Some(abi) = self.plugin_abi.get() {
            return Ok(abi);
        }
        let output = Command::new(&self.program)
            .arg("--print-plugin-abi")
            .output()
            .map_err(|source| self.failed(source))?;
        let abi = String::from_utf8(output.stdout)
            .ok()
            .map(|text| text.trim().to_string())
            .filter(|abi| output.status.success() && !abi.is_empty() && abi.lines().count() == 1)
            .ok_or_else(|| MimiumError::NoPluginAbi {
                program: self.name(),
                status: output.status,
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            })?;
        Ok(self.plugin_abi.get_or_init(|| abi))
    }

    /// Installed version, or `None` if mimium is not installed.
    ///
    /// An executable that the user selected has to exist, since a typing error would otherwise
    /// turn off the check.
    pub fn version(&self) -> Result<Option<&Version>, MimiumError> {
        if let Some(version) = self.version.get() {
            return Ok(version.as_ref());
        }
        let version = match Command::new(&self.program).arg("--version").output() {
            Err(error) if !self.is_selected && is_not_installed(&error) => None,
            Err(error) => return Err(self.failed(error)),
            // `mimium-cli` in `PATH` can be mmmpm itself, which has not installed mimium.
            Ok(output)
                if !self.is_selected && output.status.code() == Some(NOT_INSTALLED_CODE.into()) =>
            {
                None
            }
            Ok(output) => {
                let version = Some(&output)
                    .filter(|output| output.status.success())
                    .and_then(|output| parse_version(&String::from_utf8_lossy(&output.stdout)))
                    .ok_or_else(|| MimiumError::NoVersion {
                        program: self.name(),
                        status: output.status,
                        stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
                    })?;
                Some(version)
            }
        };
        Ok(self.version.get_or_init(|| version).as_ref())
    }

    /// Check the versions of mimium that a package needs.
    ///
    /// Everything is accepted if mimium is not installed, because packages can be installed
    /// before it. mimium is only asked if the package states a requirement.
    pub fn check_version(
        &self,
        name: &str,
        version: &Version,
        required: Option<&VersionReq>,
    ) -> Result<Result<(), Box<OtherMimium>>, MimiumError> {
        let Some(required) = required else {
            return Ok(Ok(()));
        };
        Ok(match self.version()? {
            Some(installed) if !satisfies(installed, required) => Err(Box::new(OtherMimium {
                name: name.to_string(),
                version: version.clone(),
                required: required.clone(),
                installed: installed.clone(),
            })),
            _ => Ok(()),
        })
    }

    /// Run mimium until it ends. `configure` adds the arguments.
    pub fn run(
        &self,
        configure: impl FnOnce(&mut Command) -> &mut Command,
    ) -> Result<ExitStatus, MimiumError> {
        configure(&mut Command::new(&self.program))
            .status()
            .map_err(|source| self.failed(source))
    }

    fn name(&self) -> String {
        self.program.to_string_lossy().into_owned()
    }

    fn failed(&self, source: io::Error) -> MimiumError {
        let program = self.name();
        match source.kind() {
            ErrorKind::NotFound => MimiumError::NotFound { program },
            _ => MimiumError::Run { program, source },
        }
    }
}

/// Version in the output of `mimium-cli --version`, such as `mimium-cli 4.2.0`
fn parse_version(output: &str) -> Option<Version> {
    output.split_whitespace().last()?.parse().ok()
}

/// Whether a program is missing. A directory in `PATH` that cannot be read is no reason to stop.
fn is_not_installed(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::NotFound | ErrorKind::PermissionDenied
    )
}

/// Whether an installed version satisfies a requirement. A pre-release counts as the release that
/// it leads to, since somebody who uses it wants to try exactly that. Only a requirement that names
/// pre-releases itself is compared with the exact version.
fn satisfies(installed: &Version, required: &VersionReq) -> bool {
    let release = Version {
        pre: Prerelease::EMPTY,
        ..installed.clone()
    };
    let names_prerelease = required
        .comparators
        .iter()
        .any(|comparator| !comparator.pre.is_empty());
    required.matches(installed) || (!names_prerelease && required.matches(&release))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_read_from_the_output() {
        let version = |output| parse_version(output).map(|version| version.to_string());
        assert_eq!(version("mimium-cli 4.2.0\r\n").as_deref(), Some("4.2.0"));
        assert_eq!(version("mimium-cli\n"), None);
        assert_eq!(version(""), None);
    }

    #[test]
    fn prerelease_counts_as_its_release() {
        let check = |installed: &str, required: &str| {
            satisfies(&installed.parse().unwrap(), &required.parse().unwrap())
        };
        assert!(check("4.2.0", ">=4.2"));
        assert!(!check("4.1.5", ">=4.2"));
        assert!(!check("5.0.0", "^4.2"));
        assert!(check("4.3.0-alpha.1", ">=4.2"));
        assert!(!check("4.2.0-alpha.1", ">=4.3"));
        assert!(check("4.3.0-alpha.2", ">=4.3.0-alpha.2"));
        assert!(!check("4.3.0-alpha.1", ">=4.3.0-alpha.2"));
    }
}
