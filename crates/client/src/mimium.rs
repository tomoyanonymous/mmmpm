//! The mimium executable

use std::cell::OnceCell;
use std::env;
use std::ffi::OsString;
use std::io::{self, ErrorKind};
use std::process::{Command, ExitStatus};
use thiserror::Error;

/// Environment variable that selects the mimium executable
const MIMIUM_CLI_ENV: &str = "MMMPM_MIMIUM_CLI";
/// Executable used when `MMMPM_MIMIUM_CLI` is not set
const DEFAULT_MIMIUM_CLI: &str = "mimium-cli";

/// Failure to use mimium
#[derive(Debug, Error)]
pub enum MimiumError {
    #[error("{program} not found. Install mimium (https://mimium.org) or set {MIMIUM_CLI_ENV}")]
    NotFound { program: String },
    #[error("Failed to run {program}")]
    Run { program: String, source: io::Error },
    #[error("'{program} --print-plugin-abi' did not print one identifier ({status}). Packages with native plugins need a version of mimium that is newer than 4.1.5. {stderr}")]
    NoPluginAbi {
        program: String,
        status: ExitStatus,
        /// What the program reported
        stderr: String,
    },
}

/// Executable that plays projects
#[derive(Debug)]
pub struct Mimium {
    program: OsString,
    plugin_abi: OnceCell<String>,
}

impl Mimium {
    /// Executable that the user selected, or the one in `PATH`.
    pub fn select() -> Self {
        Self {
            program: env::var_os(MIMIUM_CLI_ENV).unwrap_or_else(|| DEFAULT_MIMIUM_CLI.into()),
            plugin_abi: OnceCell::new(),
        }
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
