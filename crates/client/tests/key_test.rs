//! Tests of `mmmpm key`

mod common;

use common::{mmmpm, stderr_of_failure};
use std::fs;

#[test]
fn key_is_created_once_and_shown() {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("keys").join("author");
    let envs = [
        ("MMMPM_KEY_FILE", file.to_str().unwrap()),
        ("MMMPM_KEY_PASSPHRASE", "correct horse"),
    ];
    let run = |args: &[&str]| mmmpm(directory.path(), args, &envs);

    let missing = stderr_of_failure(run(&["key", "show"]));
    assert!(missing.contains("mmmpm key new"), "{missing}");

    let created = String::from_utf8(run(&["key", "new"]).stdout).unwrap();
    let content = fs::read(&file).unwrap();
    let shown = String::from_utf8(run(&["key", "show"]).stdout).unwrap();
    assert!(shown.starts_with("ed25519:"), "{shown}");
    assert!(created.contains(shown.trim()), "{created}");

    let repeated = stderr_of_failure(run(&["key", "new"]));
    assert!(repeated.contains("already exists"), "{repeated}");
    assert_eq!(fs::read(&file).unwrap(), content);
}

#[test]
fn empty_passphrase_has_to_be_explicit() {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("author");
    let envs = [
        ("MMMPM_KEY_FILE", file.to_str().unwrap()),
        ("MMMPM_KEY_PASSPHRASE", ""),
    ];
    let error = stderr_of_failure(mmmpm(directory.path(), &["key", "new"], &envs));
    assert!(error.contains("--no-passphrase"), "{error}");
    assert!(!file.exists());

    let output = mmmpm(directory.path(), &["key", "new", "--no-passphrase"], &envs);
    assert!(output.status.success());
    assert!(file.exists());
}
