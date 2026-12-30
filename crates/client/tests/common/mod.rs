//! Helpers for tests that run the mmmpm binary

// Each test file is a crate of its own, and not every one uses all helpers.
#![allow(dead_code)]

#[cfg(unix)]
pub mod registry;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// Compile a small library that exports the function by which mmmpm recognizes a plugin.
#[cfg(unix)]
pub fn build_plugin(path: &Path, function: &str) {
    let source = path.with_extension("c");
    write(
        source.clone(),
        &format!("const char *{function}(void) {{ return \"1\"; }}\n"),
    );
    // Keeps the file within the limits of the test registry
    let small: &[&str] = if cfg!(target_os = "linux") {
        &["-nostdlib", "-s", "-Wl,-z,noseparate-code"]
    } else {
        &[]
    };
    let status = Command::new("cc")
        .arg("-shared")
        .args(small)
        .arg("-o")
        .args([path, &source])
        .status()
        .unwrap();
    assert!(status.success());
    fs::remove_file(source).unwrap();
}

/// Declare plugins, each with its target, ABI and file, in the manifest of a package.
pub fn add_plugins(package: &Path, plugins: &[(&str, &str, &str)]) {
    let path = package.join("mmmpm.toml");
    let manifest = fs::read_to_string(&path).unwrap();
    let tables: String = plugins
        .iter()
        .map(|(target, abi, file)| {
            format!("\n[[plugins]]\ntarget = \"{target}\"\nabi = \"{abi}\"\nfile = \"{file}\"\n")
        })
        .collect();
    fs::write(path, manifest + &tables).unwrap();
}

/// Write a program that prints its arguments, and `abi` when it is asked for the plugin ABI.
#[cfg(unix)]
pub fn fake_mimium(path: &Path, abi: &str) {
    use std::os::unix::fs::PermissionsExt;
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = --print-plugin-abi ]; then echo '{abi}'; else echo \"$*\"; fi\n"
    );
    write(path.to_path_buf(), &script);
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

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

/// Replace the version that [`package`] writes.
pub fn set_version(root: &Path, directory: &str, version: &str) {
    let path = root.join(directory).join("mmmpm.toml");
    let manifest = fs::read_to_string(&path).unwrap();
    let changed = manifest.replace("version = \"0.1.0\"", &format!("version = \"{version}\""));
    fs::write(path, changed).unwrap();
}
