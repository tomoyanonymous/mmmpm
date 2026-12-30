//! Installation of mimium itself
//!
//! Releases of mimium are unpacked into `~/.mimium/versions/<version>/`, and `~/.mimium/versions/default`
//! contains the version in use. The installer of mmmpm also links mmmpm as `mimium-cli`. Under that
//! name, it only runs the installed mimium-cli. A link to mimium-cli itself would not do, because
//! mimium looks for its plugins beside the executable, and does not look for its library there.

use crate::cache::{move_into_place, temporary_directory};
use crate::error::{FileError, FileOperation};
use crate::http::{http_client, HttpClientError};
use crate::plugin::HOST_TARGET;
use reqwest::{Client, Response, StatusCode};
use semver::Version;
use std::env::{self, consts::EXE_SUFFIX, JoinPathsError};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use thiserror::Error;
use zip::result::ZipError;
use zip::ZipArchive;

/// Environment variable that mimium reads for additional library directories
pub const MIMIUM_LIB_PATH_ENV: &str = "MIMIUM_LIB_PATH";
/// Exit code of `mimium-cli` if mimium is not installed, which shells use for unknown commands
pub const NOT_INSTALLED_CODE: u8 = 127;

/// Environment variable that selects the page with the releases of mimium
const RELEASES_ENV: &str = "MMMPM_MIMIUM_RELEASES";
const DEFAULT_RELEASES: &str = "https://github.com/mimium-org/mimium-rs/releases";
/// File with the version that is used
const DEFAULT_FILE: &str = "default";
/// Name under which mmmpm runs mimium
const PROXY_NAME: &str = "mimium-cli";
/// Environment variable that is set for a program in `PATH` that mmmpm runs as `mimium-cli`, so that
/// two installations of mmmpm do not run each other forever
const FORWARDED_ENV: &str = "MMMPM_MIMIUM_FORWARDED";

/// Failure to install or start mimium
#[derive(Debug, Error)]
pub enum MimiumInstallError {
    #[error("Could not determine home directory")]
    HomeDirectory,
    #[error(transparent)]
    Client(#[from] HttpClientError),
    #[error("Failed to download mimium from {url}")]
    Request { url: String, source: reqwest::Error },
    #[error("Failed to download mimium from {url} ({status})")]
    Status { url: String, status: StatusCode },
    #[error("mimium {version} has no release for {HOST_TARGET}. Build mimium from source (https://mimium.org) and select it with MMMPM_MIMIUM_CLI")]
    NoRelease { version: Version },
    #[error("Failed to find the newest version of mimium at {0}")]
    NoLatest(String),
    #[error("The archive of mimium {version} is damaged")]
    Archive { version: Version, source: ZipError },
    #[error("The archive of mimium {version} does not contain {PROXY_NAME}")]
    Incomplete { version: Version },
    #[error("mimium {version} is installed, but does not start on this system{hint}: {reason}")]
    DoesNotStart {
        version: Version,
        hint: &'static str,
        reason: String,
    },
    #[error(transparent)]
    File(#[from] FileError),
    #[error("Failed to run {}", .program.display())]
    Run { program: PathBuf, source: io::Error },
    #[error("Failed to build {MIMIUM_LIB_PATH_ENV}")]
    LibraryPath(#[from] JoinPathsError),
}

/// Version of mimium that mmmpm installed
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledMimium {
    directory: PathBuf,
}

impl InstalledMimium {
    /// The version in use, or `None` if mmmpm did not install mimium.
    pub fn find() -> Option<Self> {
        let root = installations()?;
        let version = fs::read_to_string(root.join(DEFAULT_FILE)).ok()?;
        let version = Version::parse(version.trim()).ok()?;
        Some(Self::in_directory(&root, &version)).filter(|installed| installed.program().is_file())
    }

    fn in_directory(root: &Path, version: &Version) -> Self {
        Self {
            directory: root.join(version.to_string()),
        }
    }

    /// Path of `mimium-cli`
    pub fn program(&self) -> PathBuf {
        self.directory.join(format!("{PROXY_NAME}{EXE_SUFFIX}"))
    }

    /// Directory of the standard library
    pub fn library(&self) -> PathBuf {
        self.directory.join("lib")
    }
}

/// Directory with the installed versions
fn installations() -> Option<PathBuf> {
    dirs::home_dir().map(|home| home.join(".mimium").join("versions"))
}

/// Library directories for mimium: `packages`, the ones that the user configured, and then the
/// standard library.
pub fn extended_library_path(
    packages: Option<&Path>,
    library: Option<&Path>,
) -> Result<OsString, JoinPathsError> {
    let configured = env::var_os(MIMIUM_LIB_PATH_ENV).unwrap_or_default();
    let directories = packages
        .map(Path::to_path_buf)
        .into_iter()
        .chain(env::split_paths(&configured).filter(|path| !path.as_os_str().is_empty()))
        .chain(library.map(Path::to_path_buf));
    env::join_paths(directories)
}

/// Install `version` or the newest version of mimium, and use it from now on.
pub async fn handle_mimium_install(version: Option<Version>) -> Result<(), MimiumInstallError> {
    let root = installations().ok_or(MimiumInstallError::HomeDirectory)?;
    let releases = env::var(RELEASES_ENV).unwrap_or_else(|_| DEFAULT_RELEASES.to_string());
    let releases = releases.trim_end_matches('/');
    let client = http_client()?;
    let version = match version {
        Some(version) => version,
        None => newest_version(&client, releases).await?,
    };

    let installed = InstalledMimium::in_directory(&root, &version);
    if installed.program().is_file() {
        println!("mimium {version} is already installed");
    } else {
        println!("Downloading mimium {version}");
        download(&client, releases, &version, &root).await?;
    }
    check_start(&installed, &version)?;
    use_version(&root, &version)?;
    println!("Using mimium {version}");
    Ok(())
}

/// Version to which the page of the newest release leads. Unlike the API of GitHub, the page has no
/// low limit of requests.
async fn newest_version(client: &Client, releases: &str) -> Result<Version, MimiumInstallError> {
    let url = format!("{releases}/latest");
    let response = get(client, &url).await?;
    if !response.status().is_success() {
        return Err(status_error(url, &response));
    }
    response
        .url()
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .and_then(|tag| Version::parse(tag.trim_start_matches('v')).ok())
        .ok_or(MimiumInstallError::NoLatest(url))
}

/// Download and unpack a release, so that an interrupted installation leaves nothing behind.
async fn download(
    client: &Client,
    releases: &str,
    version: &Version,
    root: &Path,
) -> Result<(), MimiumInstallError> {
    let name = format!("mimium-v{version}-{HOST_TARGET}");
    let url = format!("{releases}/download/v{version}/{name}.zip");
    let mut response = get(client, &url).await?;
    if response.status() == StatusCode::NOT_FOUND {
        return Err(MimiumInstallError::NoRelease {
            version: version.clone(),
        });
    }
    if !response.status().is_success() {
        return Err(status_error(url, &response));
    }

    let temporary = temporary_directory(root)?;
    let path = temporary.path().join("mimium.zip");
    let write_error = || FileError::at(FileOperation::Write, &path);
    let mut file = File::create_new(&path).map_err(FileError::at(FileOperation::Create, &path))?;
    while let Some(part) = response
        .chunk()
        .await
        .map_err(|source| request_error(&url, source))?
    {
        file.write_all(&part).map_err(write_error())?;
    }
    drop(file);

    let file = File::open(&path).map_err(FileError::at(FileOperation::Read, &path))?;
    let unpacked = temporary.path().join("unpacked");
    ZipArchive::new(file)
        .and_then(|mut archive| archive.extract(&unpacked))
        .map_err(|source| MimiumInstallError::Archive {
            version: version.clone(),
            source,
        })?;
    let complete = InstalledMimium {
        directory: unpacked.join(name),
    };
    if !complete.program().is_file() {
        return Err(MimiumInstallError::Incomplete {
            version: version.clone(),
        });
    }
    let target = InstalledMimium::in_directory(root, version);
    // This is only called if the program is missing, so what is there is incomplete.
    if target.directory.exists() {
        fs::remove_dir_all(&target.directory)
            .map_err(FileError::at(FileOperation::Remove, &target.directory))?;
    }
    Ok(move_into_place(&complete.directory, &target.directory)?)
}

/// Run mimium once, since it can need libraries that the system does not have.
fn check_start(installed: &InstalledMimium, version: &Version) -> Result<(), MimiumInstallError> {
    let program = installed.program();
    let output = Command::new(&program)
        .arg("--version")
        .output()
        .map_err(|source| MimiumInstallError::Run { program, source })?;
    if output.status.success() {
        return Ok(());
    }
    let reason = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let hint = if reason.contains("libasound") {
        ". Install the ALSA library, which is in the package libasound2t64, libasound2 or alsa-lib, and try again"
    } else {
        ""
    };
    Err(MimiumInstallError::DoesNotStart {
        version: version.clone(),
        hint,
        reason: if reason.is_empty() {
            output.status.to_string()
        } else {
            reason
        },
    })
}

fn use_version(root: &Path, version: &Version) -> Result<(), FileError> {
    let path = root.join(DEFAULT_FILE);
    fs::write(&path, format!("{version}\n")).map_err(FileError::at(FileOperation::Write, &path))
}

async fn get(client: &Client, url: &str) -> Result<Response, MimiumInstallError> {
    client
        .get(url)
        .send()
        .await
        .map_err(|source| request_error(url, source))
}

fn request_error(url: &str, source: reqwest::Error) -> MimiumInstallError {
    MimiumInstallError::Request {
        url: url.to_string(),
        // The address after redirects is long and does not help.
        source: source.without_url(),
    }
}

fn status_error(url: String, response: &Response) -> MimiumInstallError {
    MimiumInstallError::Status {
        url,
        status: response.status(),
    }
}

/// Whether mmmpm was started as `mimium-cli`, given its first argument.
pub fn is_mimium_proxy(program: Option<OsString>) -> bool {
    program.is_some_and(|program| {
        Path::new(&program)
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                let name = name.to_ascii_lowercase();
                name.strip_suffix(".exe").unwrap_or(&name) == PROXY_NAME
            })
    })
}

/// Run the installed mimium-cli with its library, or else another `mimium-cli` in `PATH`, which the
/// link to mmmpm would otherwise hide.
pub fn run_mimium_proxy(
    arguments: impl Iterator<Item = OsString>,
) -> Result<ExitCode, MimiumInstallError> {
    let (program, variable, value) = match InstalledMimium::find() {
        Some(installed) => (
            installed.program(),
            MIMIUM_LIB_PATH_ENV,
            extended_library_path(None, Some(&installed.library()))?,
        ),
        None => match other_mimium() {
            Some(program) => (program, FORWARDED_ENV, "1".into()),
            None => {
                eprintln!("Error: mimium is not installed. Run 'mmmpm mimium install'");
                return Ok(ExitCode::from(NOT_INSTALLED_CODE));
            }
        },
    };
    let mut command = Command::new(&program);
    command.args(arguments).env(variable, value);
    run_instead(command).map_err(|source| MimiumInstallError::Run { program, source })
}

/// `mimium-cli` in `PATH` that is not this program
fn other_mimium() -> Option<PathBuf> {
    if env::var_os(FORWARDED_ENV).is_some() {
        return None;
    }
    let own = env::current_exe().ok()?.canonicalize().ok()?;
    env::split_paths(&env::var_os("PATH")?)
        .map(|directory| directory.join(format!("{PROXY_NAME}{EXE_SUFFIX}")))
        .filter(|path| path.is_file())
        .find(|path| {
            path.canonicalize().is_ok_and(|path| {
                // On Windows, the link is a file of its own beside mmmpm.
                path != own && (cfg!(unix) || path.parent() != own.parent())
            })
        })
}

/// Replace this process, so that signals reach mimium directly.
#[cfg(unix)]
fn run_instead(mut command: Command) -> io::Result<ExitCode> {
    use std::os::unix::process::CommandExt;
    Err(command.exec())
}

#[cfg(not(unix))]
fn run_instead(mut command: Command) -> io::Result<ExitCode> {
    let code = command.status()?.code();
    Ok(code
        .and_then(|code| u8::try_from(code).ok())
        .map_or(ExitCode::FAILURE, ExitCode::from))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_is_recognized_by_its_name() {
        let is_proxy = |name: &str| is_mimium_proxy(Some(name.into()));
        assert!(is_proxy("mimium-cli"));
        assert!(is_proxy("/home/a/.mimium/bin/mimium-cli"));
        assert!(is_proxy("mimium-cli.exe"));
        assert!(!is_proxy("mmmpm"));
        assert!(!is_mimium_proxy(None));
    }
}
