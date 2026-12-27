//! Fetching packages from git repositories
//!
//! The `git` executable does the network access, so that the credentials and proxies a user has
//! configured for git also work here.

use crate::error::{FileError, FileOperation};
use sha2::{Digest, Sha256};
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use thiserror::Error;

/// Environment variable that selects the directory for downloaded packages
const CACHE_DIR_ENV: &str = "MMMPM_CACHE_DIR";
/// Bytes of the URL hash used in the name of a checkout directory
const URL_HASH_BYTES: usize = 8;

/// Parts of git messages for a repository that is missing or that the user cannot access.
///
/// Hosts such as GitHub answer the same in both cases, to keep private repositories secret.
const UNREADABLE_REPOSITORY_MESSAGES: [&str; 8] = [
    "could not read Username",
    "could not read Password",
    "Authentication failed",
    "Permission denied",
    "Repository not found",
    "' not found",
    "returned error: 403",
    "does not appear to be a git repository",
];

/// Failure to get a package from a git repository
#[derive(Debug, Error)]
pub enum GitError {
    #[error("Could not determine home directory. Set {CACHE_DIR_ENV}")]
    HomeDirectory,
    #[error("git not found. Install git (https://git-scm.com) to use git dependencies")]
    GitNotFound,
    #[error("Failed to run git")]
    Run(#[source] io::Error),
    #[error(
        "Could not read the repository {url}. Either the URL is wrong, or the repository is \
         private and git has no access to it (git: {message})"
    )]
    UnreadableRepository { url: String, message: String },
    #[error("git {command} failed for {url}: {message}")]
    Command {
        command: &'static str,
        url: String,
        message: String,
    },
    #[error(
        "'{0}' is not a URL or an absolute path. Use {{ path = \"...\" }} for a package in a local \
         directory"
    )]
    RelativeUrl(String),
    #[error("'{0}' is not a valid tag name")]
    InvalidTag(String),
    #[error("Tag '{tag}' not found in {url}")]
    TagNotFound { tag: String, url: String },
    #[error(transparent)]
    File(#[from] FileError),
}

/// Reject a relative path, whose meaning would depend on the directory in which mmmpm runs.
pub fn validate_url(url: &str) -> Result<(), GitError> {
    // Like git, take `host:path` as an address only if no slash comes before the colon.
    let has_host_or_scheme = url
        .split_once(':')
        .is_some_and(|(start, _)| !start.contains('/'));
    if has_host_or_scheme || Path::new(url).is_absolute() {
        Ok(())
    } else {
        Err(GitError::RelativeUrl(url.to_string()))
    }
}

/// Commit that a tag currently points to in the repository.
pub fn resolve_tag(url: &str, tag: &str) -> Result<String, GitError> {
    let name = format!("refs/tags/{tag}");
    git("check-ref-format", url, [name.as_str()]).map_err(|error| match error {
        GitError::Command { .. } => GitError::InvalidTag(tag.to_string()),
        other => other,
    })?;

    // An annotated tag is an object of its own. git lists its commit under the name with `^{}`.
    let peeled = format!("{name}^{{}}");
    let listing = git("ls-remote", url, ["--", url, &name, &peeled])?;
    let find = |wanted: &str| {
        listing
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .find(|(_, name)| *name == wanted)
            .map(|(commit, _)| commit.to_string())
    };
    find(&peeled)
        .or_else(|| find(&name))
        .ok_or_else(|| GitError::TagNotFound {
            tag: tag.to_string(),
            url: url.to_string(),
        })
}

/// Canonical directory with the files of a commit, downloaded unless it is already in the cache.
pub fn checkout(url: &str, commit: &str) -> Result<PathBuf, GitError> {
    let repository_dir = cache_dir()?.join("git").join(repository_key(url));
    let target = repository_dir.join(commit);
    if !target.is_dir() {
        download(url, commit, &repository_dir, &target)?;
    }
    Ok(target
        .canonicalize()
        .map_err(FileError::at(FileOperation::Read, &target))?)
}

fn download(url: &str, commit: &str, repository_dir: &Path, target: &Path) -> Result<(), GitError> {
    eprintln!("Fetching {url} ({commit})");
    fs::create_dir_all(repository_dir)
        .map_err(FileError::at(FileOperation::Create, repository_dir))?;
    // Only a complete checkout is moved to `target`, so an interrupted download leaves nothing.
    let temporary = tempfile::Builder::new()
        .prefix(".download-")
        .tempdir_in(repository_dir)
        .map_err(FileError::at(FileOperation::Create, repository_dir))?;
    let git_dir = temporary.path().join("git");
    let files = temporary.path().join("files");
    fs::create_dir(&files).map_err(FileError::at(FileOperation::Create, &files))?;

    let in_repository = |command: &'static str, args: &[&str]| {
        let directories = [
            OsStr::new("--git-dir"),
            git_dir.as_os_str(),
            OsStr::new("--work-tree"),
            files.as_os_str(),
        ];
        run_git(command, url, &directories, args)
    };
    git(
        "init",
        url,
        [
            OsStr::new("--quiet"),
            OsStr::new("--bare"),
            git_dir.as_os_str(),
        ],
    )?;
    in_repository("remote", &["add", "--", "origin", url])?;
    in_repository("fetch", &["--quiet", "--depth", "1", "origin", commit])?;
    in_repository("checkout", &["--quiet", "--force", commit, "--", "."])?;

    match fs::rename(&files, target) {
        // Another process may have finished the same download first.
        Err(_) if target.is_dir() => Ok(()),
        result => Ok(result.map_err(FileError::at(FileOperation::Create, target))?),
    }
}

fn git<S: AsRef<OsStr>, const N: usize>(
    command: &'static str,
    url: &str,
    args: [S; N],
) -> Result<String, GitError> {
    run_git::<&str, S>(command, url, &[], &args)
}

/// Run git without the repository and the line ending conversion of the current environment.
fn run_git<G: AsRef<OsStr>, S: AsRef<OsStr>>(
    command: &'static str,
    url: &str,
    global_args: &[G],
    args: &[S],
) -> Result<String, GitError> {
    let output = Command::new("git")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        // Fail at once instead of asking for a user name, which would hide a wrong URL.
        .env("GIT_TERMINAL_PROMPT", "0")
        // `command_error` reads the messages, so they must not be translated.
        .env("LC_ALL", "C")
        .args([
            "-c",
            "core.autocrlf=false",
            "-c",
            "advice.detachedHead=false",
        ])
        .args(global_args)
        .arg(command)
        .args(args)
        .output()
        .map_err(|source| match source.kind() {
            io::ErrorKind::NotFound => GitError::GitNotFound,
            _ => GitError::Run(source),
        })?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        return Err(command_error(command, url, message.trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn command_error(command: &'static str, url: &str, message: &str) -> GitError {
    let url = url.to_string();
    let is_unreadable = UNREADABLE_REPOSITORY_MESSAGES
        .iter()
        .any(|part| message.contains(part));
    let message = message.to_string();
    if is_unreadable {
        GitError::UnreadableRepository { url, message }
    } else {
        GitError::Command {
            command,
            url,
            message,
        }
    }
}

fn cache_dir() -> Result<PathBuf, GitError> {
    env::var_os(CACHE_DIR_ENV)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".mmmpm").join("cache")))
        .ok_or(GitError::HomeDirectory)
}

/// Directory name of a repository: a readable part and a hash that separates equal names.
fn repository_key(url: &str) -> String {
    let name: String = url
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .rsplit(['/', '\\', ':'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    let hash: String = Sha256::digest(url)
        .iter()
        .take(URL_HASH_BYTES)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{name}-{hash}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_keys_are_readable_and_distinct() {
        let first = repository_key("https://example.com/a/my-synth.git");
        assert!(first.starts_with("my-synth-"), "{first}");
        assert_ne!(first, repository_key("https://example.com/b/my-synth.git"));
        assert!(repository_key("https://example.com/..").starts_with('-'));
    }

    #[test]
    fn relative_urls_are_rejected() {
        [
            "https://example.com/a.git",
            "git@example.com:a/b.git",
            "file:///a",
        ]
        .iter()
        .for_each(|url| assert!(validate_url(url).is_ok(), "{url}"));
        ["../synth", "./synth", "synth", "a/b:c", ""]
            .iter()
            .for_each(|url| assert!(validate_url(url).is_err(), "{url}"));
    }

    #[test]
    fn only_access_errors_suggest_a_private_repository() {
        let suggests_private = |message: &str| {
            command_error("ls-remote", "u", message)
                .to_string()
                .contains("private")
        };
        [
            "fatal: could not read Username for 'https://github.com': terminal prompts disabled",
            "remote: Repository not found.\nfatal: repository 'https://github.com/a/b/' not found",
            "git@github.com: Permission denied (publickey).",
        ]
        .iter()
        .for_each(|message| assert!(suggests_private(message), "{message}"));
        [
            "fatal: unable to access 'https://x/': Could not resolve host: x",
            "fatal: remote error: upload-pack: not our ref 00",
        ]
        .iter()
        .for_each(|message| assert!(!suggests_private(message), "{message}"));
    }
}
