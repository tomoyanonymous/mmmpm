//! Integration tests for mmmpm init command

use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

/// Get the path to the built mmmpm binary
fn get_mmmpm_binary() -> String {
    std::env::var("CARGO_BIN_EXE_mmmpm").unwrap_or_else(|_| {
        // Fallback: try to find the binary in the typical debug build location
        let manifest_dir = env!("CARGO_MANIFEST_DIR");
        let parent = Path::new(manifest_dir).parent().unwrap().parent().unwrap();
        format!("{}/target/debug/mmmpm", parent.display())
    })
}

/// Command for mmmpm with an author in the git config, so that init does not ask for one
fn mmmpm_with_author() -> Command {
    let mut command = Command::new(get_mmmpm_binary());
    command.envs([
        ("GIT_CONFIG_COUNT", "2"),
        ("GIT_CONFIG_KEY_0", "user.name"),
        ("GIT_CONFIG_VALUE_0", "Test Author"),
        ("GIT_CONFIG_KEY_1", "user.email"),
        ("GIT_CONFIG_VALUE_1", "author@example.com"),
    ]);
    command
}

/// Run mmmpm init command in a temporary directory
fn run_init(package_name: &str) -> (TempDir, std::process::Output) {
    let temp_dir = TempDir::new().expect("Failed to create temp directory");
    let output = mmmpm_with_author()
        .arg("init")
        .arg(package_name)
        .current_dir(temp_dir.path())
        .output()
        .expect("Failed to execute mmmpm");
    (temp_dir, output)
}

#[test]
fn test_init_creates_mmmpm_toml() {
    let (temp_dir, output) = run_init("test-package");

    assert!(
        output.status.success(),
        "init command failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let manifest_path = temp_dir.path().join("mmmpm.toml");
    assert!(
        manifest_path.exists(),
        "mmmpm.toml was not created in {}",
        temp_dir.path().display()
    );
}

#[test]
fn test_init_manifest_contains_name() {
    let (temp_dir, output) = run_init("my-package");

    assert!(output.status.success());

    let manifest_path = temp_dir.path().join("mmmpm.toml");
    let content = fs::read_to_string(&manifest_path).expect("Failed to read mmmpm.toml");

    assert!(content.contains("name = \"my-package\""));
}

#[test]
fn test_init_manifest_default_values() {
    let (temp_dir, output) = run_init("test-pkg");

    assert!(output.status.success());

    let manifest_path = temp_dir.path().join("mmmpm.toml");
    let content = fs::read_to_string(&manifest_path).expect("Failed to read mmmpm.toml");

    // Check default values
    assert!(content.contains("version = \"0.1.0\""));
    assert!(content.contains("license = \"MIT\""));
    assert!(content.contains("type = \"library\""));
}

#[test]
fn test_init_fails_if_file_exists() {
    let temp_dir = TempDir::new().expect("Failed to create temp directory");

    // Create mmmpm.toml file first
    let manifest_path = temp_dir.path().join("mmmpm.toml");
    fs::write(&manifest_path, "name = \"existing-package\"")
        .expect("Failed to create existing mmmpm.toml");

    // Try to run init
    let output = mmmpm_with_author()
        .arg("init")
        .arg("new-package")
        .current_dir(temp_dir.path())
        .output()
        .expect("Failed to execute mmmpm");

    assert!(
        !output.status.success(),
        "init should fail when mmmpm.toml exists"
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("already exists"),
        "Error message should mention file already exists, got: {stderr}"
    );
}

#[test]
fn test_init_valid_package_names() {
    let valid_names = vec![
        "my-package",
        "my_package",
        "my-package_123",
        "package123",
        "a",
        "test_123-pkg",
    ];

    for name in valid_names {
        let (temp_dir, output) = run_init(name);

        assert!(
            output.status.success(),
            "init failed for valid name '{}': {}",
            name,
            String::from_utf8_lossy(&output.stderr)
        );

        let manifest_path = temp_dir.path().join("mmmpm.toml");
        assert!(
            manifest_path.exists(),
            "mmmpm.toml not created for valid name '{}'",
            name
        );

        let content = fs::read_to_string(&manifest_path).expect("Failed to read mmmpm.toml");
        assert!(
            content.contains(&format!("name = \"{name}\"")),
            "Package name not found in manifest for '{}'",
            name
        );
    }
}

#[test]
fn test_init_rejects_uppercase_letters() {
    let temp_dir = TempDir::new().expect("Failed to create temp directory");

    let output = mmmpm_with_author()
        .arg("init")
        .arg("MyPackage")
        .current_dir(temp_dir.path())
        .output()
        .expect("Failed to execute mmmpm");

    assert!(
        !output.status.success(),
        "init should reject uppercase letters"
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("lowercase"),
        "Error should mention lowercase requirement, got: {stderr}"
    );
}

#[test]
fn test_init_rejects_spaces() {
    let temp_dir = TempDir::new().expect("Failed to create temp directory");

    let output = mmmpm_with_author()
        .arg("init")
        .arg("my package")
        .current_dir(temp_dir.path())
        .output()
        .expect("Failed to execute mmmpm");

    assert!(!output.status.success(), "init should reject spaces");
}

#[test]
fn test_init_rejects_special_characters() {
    let invalid_names = vec!["my@package", "my.package", "my/package", "my#pkg"];

    for name in invalid_names {
        let temp_dir = TempDir::new().expect("Failed to create temp directory");

        let output = mmmpm_with_author()
            .arg("init")
            .arg(name)
            .current_dir(temp_dir.path())
            .output()
            .expect("Failed to execute mmmpm");

        assert!(
            !output.status.success(),
            "init should reject special character in '{}'",
            name
        );
    }
}

#[test]
fn test_init_rejects_empty_name() {
    let temp_dir = TempDir::new().expect("Failed to create temp directory");

    let output = mmmpm_with_author()
        .arg("init")
        .arg("")
        .current_dir(temp_dir.path())
        .output()
        .expect("Failed to execute mmmpm");

    // This might be caught by clap rather than our validation
    // but let's verify it fails in any case
    assert!(!output.status.success(), "init should reject empty name");
}

#[test]
fn test_init_manifest_is_valid_toml() {
    let (temp_dir, output) = run_init("valid-package");

    assert!(output.status.success());

    let manifest_path = temp_dir.path().join("mmmpm.toml");
    let content = fs::read_to_string(&manifest_path).expect("Failed to read mmmpm.toml");

    // Try to parse as TOML
    let parsed: Result<toml::Value, _> = toml::from_str(&content);
    assert!(
        parsed.is_ok(),
        "Generated mmmpm.toml is not valid TOML: {}",
        parsed.unwrap_err()
    );

    // Verify it has required fields
    let toml_value = parsed.unwrap();
    assert!(toml_value.get("name").is_some(), "Missing 'name' field");
    assert!(
        toml_value.get("version").is_some(),
        "Missing 'version' field"
    );
    assert!(
        toml_value.get("authors").is_some(),
        "Missing 'authors' field"
    );
    assert!(
        toml_value.get("license").is_some(),
        "Missing 'license' field"
    );
    assert!(toml_value.get("type").is_some(), "Missing 'type' field");
}

#[test]
fn test_init_multiple_packages_different_dirs() {
    let names = vec!["pkg1", "pkg2", "pkg3"];

    for name in names {
        let (temp_dir, output) = run_init(name);

        assert!(
            output.status.success(),
            "Failed to create package: {}",
            name
        );

        let manifest_path = temp_dir.path().join("mmmpm.toml");
        let content = fs::read_to_string(&manifest_path).expect("Failed to read mmmpm.toml");

        assert!(
            content.contains(&format!("name = \"{name}\"")),
            "Package name mismatch for {}",
            name
        );
    }
}

/// The answers are saved, so that the next package does not ask again.
#[cfg(unix)]
#[test]
fn test_init_asks_for_author_once() {
    use std::io::Write;
    use std::process::Stdio;

    let home = TempDir::new().unwrap();
    let init = |answers: &str| {
        let project = TempDir::new().unwrap();
        let mut child = Command::new(get_mmmpm_binary())
            .args(["init", "my-package"])
            .current_dir(project.path())
            .env("HOME", home.path())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(answers.as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
        fs::read_to_string(project.path().join("mmmpm.toml")).unwrap()
    };

    let first = init("Ann\nann@example.com\n");
    assert!(first.contains("authors = [\"Ann\"]"), "{first}");
    assert!(
        first.contains("contact_email = \"ann@example.com\""),
        "{first}"
    );
    assert_eq!(init(""), first);
}

#[test]
#[cfg(target_os = "linux")]
fn missing_certificates_are_explained() {
    let home = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();
    let run = |args: &[&str]| {
        mmmpm_with_author()
            .args(args)
            .current_dir(project.path())
            .env("HOME", home.path())
            .env("MMMPM_REGISTRY", "https://registry.invalid")
            .env("SSL_CERT_FILE", "/nonexistent")
            .env("SSL_CERT_DIR", "/nonexistent")
            .output()
            .unwrap()
    };
    assert!(run(&["init", "my-song"]).status.success());
    let output = run(&["add", "my-synth"]);
    assert_eq!(output.status.code(), Some(1));
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains("ca-certificates"), "{message}");
}
