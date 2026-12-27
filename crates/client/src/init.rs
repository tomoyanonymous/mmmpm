//! Package initialization functionality

use crate::error::{FileError, FileOperation};
use crate::project::MANIFEST_FILE;
use mmmpm_common::{validate_package_name, PackageManifest, PackageNameError};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use thiserror::Error;

/// Failure to initialize a package
#[derive(Debug, Error)]
pub enum InitError {
    #[error(transparent)]
    Name(#[from] PackageNameError),
    #[error("{MANIFEST_FILE} already exists in this directory")]
    ManifestExists,
    #[error("Could not determine home directory")]
    HomeDirectory,
    #[error(transparent)]
    File(#[from] FileError),
    #[error("Failed to parse {}", .path.display())]
    ParseConfig {
        path: PathBuf,
        source: Box<toml::de::Error>,
    },
    #[error("Failed to serialize config")]
    SerializeConfig(#[source] toml::ser::Error),
    #[error("Failed to serialize {MANIFEST_FILE}")]
    SerializeManifest(#[source] toml::ser::Error),
    #[error("Failed to read the author information")]
    Prompt(#[source] io::Error),
    #[error("Author name cannot be empty")]
    EmptyAuthorName,
    #[error("Author email cannot be empty")]
    EmptyAuthorEmail,
}

/// Get or create .mmmpm config directory
fn get_mmmpm_dir() -> Result<PathBuf, InitError> {
    let dir = dirs::home_dir()
        .ok_or(InitError::HomeDirectory)?
        .join(".mmmpm");

    if !dir.exists() {
        fs::create_dir_all(&dir).map_err(FileError::at(FileOperation::Create, &dir))?;
    }

    Ok(dir)
}

/// Read author from .mmmpm/config file
fn read_config_author() -> Result<Option<(String, String)>, InitError> {
    let config_path = get_mmmpm_dir()?.join("config");

    if !config_path.exists() {
        return Ok(None);
    }

    let content = fs::read_to_string(&config_path)
        .map_err(FileError::at(FileOperation::Read, &config_path))?;
    let config: toml::Value =
        toml::from_str(&content).map_err(|source| InitError::ParseConfig {
            path: config_path,
            source: Box::new(source),
        })?;

    let name = config
        .get("author_name")
        .and_then(|v| v.as_str())
        .map(String::from);
    let email = config
        .get("author_email")
        .and_then(|v| v.as_str())
        .map(String::from);

    if let (Some(name), Some(email)) = (name, email) {
        Ok(Some((name, email)))
    } else {
        Ok(None)
    }
}

/// Write author to .mmmpm/config file
fn write_config_author(name: &str, email: &str) -> Result<(), InitError> {
    let config_path = get_mmmpm_dir()?.join("config");

    let mut config: toml::Value = if config_path.exists() {
        let content = fs::read_to_string(&config_path)
            .map_err(FileError::at(FileOperation::Read, &config_path))?;
        toml::from_str(&content).unwrap_or_else(|_| toml::Value::Table(toml::value::Table::new()))
    } else {
        toml::Value::Table(toml::value::Table::new())
    };

    config["author_name"] = toml::value::Value::String(name.to_string());
    config["author_email"] = toml::value::Value::String(email.to_string());

    let content = toml::to_string_pretty(&config).map_err(InitError::SerializeConfig)?;
    fs::write(&config_path, content).map_err(FileError::at(FileOperation::Write, &config_path))?;

    Ok(())
}

/// Try to get author from git config
fn get_git_author() -> Option<(String, String)> {
    let name_output = Command::new("git")
        .args(["config", "user.name"])
        .output()
        .ok()?;

    if !name_output.status.success() {
        return None;
    }

    let name = String::from_utf8(name_output.stdout)
        .ok()?
        .trim()
        .to_string();

    if name.is_empty() {
        return None;
    }

    let email_output = Command::new("git")
        .args(["config", "user.email"])
        .output()
        .ok()?;

    if !email_output.status.success() {
        return None;
    }

    let email = String::from_utf8(email_output.stdout)
        .ok()?
        .trim()
        .to_string();

    if email.is_empty() {
        return None;
    }

    Some((name, email))
}

/// Ask for one line of text on the terminal
fn prompt(label: &str) -> Result<String, InitError> {
    let read_answer = || {
        print!("{label}: ");
        io::stdout().flush()?;
        io::stdin().lines().next().transpose()
    };
    read_answer()
        .map(|answer| answer.unwrap_or_default().trim().to_string())
        .map_err(InitError::Prompt)
}

/// Prompt user for author information interactively
fn prompt_for_author() -> Result<(String, String), InitError> {
    println!("\n Git author not found. Please enter your author information:");

    let name = prompt("Name")?;
    if name.is_empty() {
        return Err(InitError::EmptyAuthorName);
    }
    let email = prompt("Email")?;
    if email.is_empty() {
        return Err(InitError::EmptyAuthorEmail);
    }

    // Save to config for future use
    write_config_author(&name, &email)?;

    Ok((name, email))
}

/// Resolve author from config, git, or interactive prompt
fn resolve_author() -> Result<(String, String), InitError> {
    // Try .mmmpm/config first
    if let Ok(Some((name, email))) = read_config_author() {
        println!("Using author from config: {name} <{email}>");
        return Ok((name, email));
    }

    // Try git config
    if let Some((name, email)) = get_git_author() {
        println!("Using author from git config: {name} <{email}>");
        return Ok((name, email));
    }

    // Fall back to interactive prompt
    prompt_for_author()
}

/// Handle the init command
pub fn handle_init(package_name: &str) -> Result<(), InitError> {
    // Validate package name
    validate_package_name(package_name)?;

    // Check if mmmpm.toml already exists
    let manifest_path = Path::new(MANIFEST_FILE);
    if manifest_path.exists() {
        return Err(InitError::ManifestExists);
    }

    // Resolve author
    let (author_name, author_email) = resolve_author()?;

    // Create manifest with defaults
    let manifest = PackageManifest {
        name: package_name.to_string(),
        author: author_name,
        author_email: Some(author_email),
        ..Default::default()
    };

    // Serialize to TOML
    let toml_content = toml::to_string_pretty(&manifest).map_err(InitError::SerializeManifest)?;

    // Write to file
    fs::write(manifest_path, toml_content)
        .map_err(FileError::at(FileOperation::Write, manifest_path))?;

    println!("Created mmmpm.toml for package: {package_name}");

    Ok(())
}
