//! Helpers for tests that run the mmmpm binary

// Each test file is a crate of its own, and not every one uses all helpers.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub fn write(path: PathBuf, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// Write a package whose entry file is `<directory>.mmm`.
pub fn package(workspace: &Path, directory: &str, name: &str, dependencies: &str) {
    write(
        workspace.join(directory).join("mmmpm.toml"),
        &format!(
            "name = \"{name}\"\nversion = \"0.1.0\"\nauthor = \"a\"\nlicense = \"MIT\"\ntype = \"library\"\nentry = \"{directory}.mmm\"\n\n[dependencies]\n{dependencies}"
        ),
    );
    write(
        workspace.join(directory).join(format!("{directory}.mmm")),
        "pub fn value(){ 1.0 }\n",
    );
}

pub fn mmmpm(directory: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mmmpm"))
        .args(args)
        .current_dir(directory)
        .env_remove("MIMIUM_LIB_PATH")
        .envs(envs.iter().copied())
        .output()
        .unwrap()
}

pub fn stderr_of_failure(output: Output) -> String {
    assert!(!output.status.success(), "command should fail");
    String::from_utf8(output.stderr).unwrap()
}
