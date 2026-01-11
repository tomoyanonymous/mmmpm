//! Package initialization functionality

use anyhow::{anyhow, Context, Result};
use mmmpm_common::PackageManifest;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::Command;

/// Validate package name format: lowercase letters, numbers, hyphens, underscores
pub fn validate_package_name(name: &str) -> Result<()> {
    if name.is_empty() {
        return Err(anyhow!("Package name cannot be empty"));
    }

    let valid_chars = name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if !valid_chars {
        return Err(anyhow!(
            "Package name must contain only lowercase letters, numbers, hyphens, and underscores"
        ));
    }

    Ok(())
}

/// Get or create .mmmpm config directory
fn get_mmmpm_dir() -> Result<std::path::PathBuf> {
    let dir = dirs::home_dir()
        .ok_or_else(|| anyhow!("Could not determine home directory"))?
        .join(".mmmpm");

    if !dir.exists() {
        fs::create_dir_all(&dir).context("Failed to create .mmmpm directory")?;
    }

    Ok(dir)
}

/// Read author from .mmmpm/config file
fn read_config_author() -> Result<Option<(String, String)>> {
    let config_path = get_mmmpm_dir()?.join("config");

    if !config_path.exists() {
        return Ok(None);
    }

    let content = fs::read_to_string(&config_path).context("Failed to read .mmmpm/config")?;
    let config: toml::Value = toml::from_str(&content).context("Failed to parse .mmmpm/config")?;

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
fn write_config_author(name: &str, email: &str) -> Result<()> {
    let config_path = get_mmmpm_dir()?.join("config");

    let mut config: toml::Value = if config_path.exists() {
        let content = fs::read_to_string(&config_path).context("Failed to read .mmmpm/config")?;
        toml::from_str(&content).unwrap_or_else(|_| toml::Value::Table(toml::value::Table::new()))
    } else {
        toml::Value::Table(toml::value::Table::new())
    };

    config["author_name"] = toml::value::Value::String(name.to_string());
    config["author_email"] = toml::value::Value::String(email.to_string());

    let content = toml::to_string_pretty(&config).context("Failed to serialize config")?;
    fs::write(&config_path, content).context("Failed to write .mmmpm/config")?;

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

/// Prompt user for author information interactively
fn prompt_for_author() -> Result<(String, String)> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();

    println!("\n Git author not found. Please enter your author information:");

    write!(stdout, "Name: ")?;
    stdout.flush()?;
    let mut name = String::new();
    stdin.read_line(&mut name)?;
    let name = name.trim().to_string();

    if name.is_empty() {
        return Err(anyhow!("Author name cannot be empty"));
    }

    write!(stdout, "Email: ")?;
    stdout.flush()?;
    let mut email = String::new();
    stdin.read_line(&mut email)?;
    let email = email.trim().to_string();

    if email.is_empty() {
        return Err(anyhow!("Author email cannot be empty"));
    }

    // Save to config for future use
    write_config_author(&name, &email)?;

    Ok((name, email))
}

/// Resolve author from config, git, or interactive prompt
fn resolve_author() -> Result<(String, String)> {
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
pub fn handle_init(package_name: &str) -> Result<()> {
    // Validate package name
    validate_package_name(package_name)?;

    // Check if mmmpm.toml already exists
    let manifest_path = Path::new("mmmpm.toml");
    if manifest_path.exists() {
        return Err(anyhow!("mmmpm.toml already exists in this directory"));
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
    let toml_content = toml::to_string_pretty(&manifest)?;

    // Write to file
    fs::write(manifest_path, toml_content).context("Failed to write mmmpm.toml")?;

    println!("Created mmmpm.toml for package: {package_name}");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_package_name_valid() {
        assert!(validate_package_name("my-package").is_ok());
        assert!(validate_package_name("my_package").is_ok());
        assert!(validate_package_name("my-package_123").is_ok());
        assert!(validate_package_name("a").is_ok());
        assert!(validate_package_name("b_c-d1").is_ok());
    }

    #[test]
    fn test_validate_package_name_uppercase() {
        let result = validate_package_name("My-Package");
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("lowercase"));
    }

    #[test]
    fn test_validate_package_name_with_spaces() {
        let result = validate_package_name("my package");
        assert!(result.is_err());
    }

    #[test]
    fn test_validate_package_name_with_special_chars() {
        let result = validate_package_name("my@package");
        assert!(result.is_err());

        let result = validate_package_name("my.package");
        assert!(result.is_err());

        let result = validate_package_name("my/package");
        assert!(result.is_err());
    }

    #[test]
    fn test_validate_package_name_empty() {
        let result = validate_package_name("");
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("empty"));
    }

    #[test]
    fn test_validate_package_name_numbers() {
        assert!(validate_package_name("package123").is_ok());
        assert!(validate_package_name("123package").is_ok());
    }
}
