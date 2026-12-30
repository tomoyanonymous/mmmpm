//! Tests of packages with native plugins

// Shared libraries are built with the C compiler of a Unix system.
#![cfg(unix)]

mod common;

use common::{add_plugins, build_plugin, fake_mimium, mmmpm, package, stderr_of_failure, write};
use mmmpm_client::plugin::HOST_TARGET;
use std::env::consts::DLL_EXTENSION;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;
use tempfile::TempDir;

/// Run mmmpm with a home directory and a mimium of its own.
fn run(workspace: &Path, directory: &str, args: &[&str]) -> Output {
    let envs = [
        ("HOME", workspace.join("home")),
        ("MMMPM_MIMIUM_CLI", workspace.join("mimium")),
    ];
    let envs = envs
        .each_ref()
        .map(|(name, path)| (*name, path.to_str().unwrap()));
    mmmpm(&workspace.join(directory), args, &envs)
}

/// Name without extension and target of each file in the directory that mimium was told to load.
fn played_plugins(arguments: &str) -> Vec<(String, PathBuf)> {
    let directory = arguments
        .strip_prefix("--plugin-dir ")
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap();
    let mut plugins: Vec<(String, PathBuf)> = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .map(|link| {
            assert_eq!(link.extension(), Some(DLL_EXTENSION.as_ref()));
            let name = link.file_stem().unwrap().to_str().unwrap().to_string();
            (name, link.canonicalize().unwrap())
        })
        .collect();
    plugins.sort();
    plugins
}

fn stdout(output: Output) -> String {
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn plugins_of_the_project_and_its_packages_are_played() {
    let temp = TempDir::new().unwrap();
    let workspace = temp.path().canonicalize().unwrap();
    fake_mimium(&workspace.join("mimium"), "1");
    package(
        &workspace,
        "app",
        "app",
        "synth = { path = \"../synth\" }\n",
    );
    package(&workspace, "synth", "synth", "");
    write(workspace.join("synth/build/synth.so"), "");
    write(workspace.join("app/app.so"), "");
    add_plugins(
        &workspace.join("synth"),
        &[
            ("some-other-system", "1", "build/missing.so"),
            (HOST_TARGET, "1", "build/synth.so"),
        ],
    );

    // Nothing is installed before the user allows the plugin.
    let error = stderr_of_failure(run(&workspace, "app", &["install"]));
    assert!(error.contains("--allow-plugins"), "{error}");
    assert!(error.contains("synth 0.1.0"), "{error}");
    assert!(!workspace.join("app/mmmpm.lock").exists());
    stdout(run(&workspace, "app", &["install", "--allow-plugins"]));

    // The answer is remembered, but not for another plugin.
    let source = format!("{}/app/app.mmm", workspace.display());
    let synth = (
        "libmimium_synth".to_string(),
        workspace.join("synth/build/synth.so"),
    );
    let played = stdout(run(&workspace, "app", &["play", "--", "--no-gui"]));
    assert!(
        played.ends_with(&format!(" --no-gui {source}\n")),
        "{played}"
    );
    assert_eq!(played_plugins(&played), std::slice::from_ref(&synth));
    add_plugins(&workspace.join("app"), &[(HOST_TARGET, "1", "app.so")]);
    let error = stderr_of_failure(run(&workspace, "app", &["play"]));
    assert!(error.contains("app 0.1.0 (this project)"), "{error}");
    let played = stdout(run(&workspace, "app", &["play", "--allow-plugins"]));
    let app = ("libmimium_app".to_string(), workspace.join("app/app.so"));
    assert_eq!(played_plugins(&played), [app, synth]);
}

#[test]
fn unusable_plugins_are_explained() {
    let temp = TempDir::new().unwrap();
    let workspace = temp.path();
    package(workspace, "app", "app", "synth = { path = \"../synth\" }\n");
    package(workspace, "synth", "synth", "");
    add_plugins(&workspace.join("synth"), &[(HOST_TARGET, "1", "synth.so")]);
    let error = || stderr_of_failure(run(workspace, "app", &["install", "--allow-plugins"]));
    assert!(error().contains("Install mimium"), "{}", error());
    fake_mimium(&workspace.join("mimium"), "2");
    let message = error();
    assert!(message.contains("with the plugin ABI '2'"), "{message}");
    assert!(message.contains("with the plugin ABI '1'"), "{message}");
    fake_mimium(&workspace.join("mimium"), "1");
    assert!(error().contains("Build it first"), "{}", error());
    // Older versions of mimium do not know the option.
    write(workspace.join("mimium"), "#!/bin/sh\nexit 2\n");
    assert!(error().contains("newer version"), "{}", error());
}

#[test]
fn only_usable_plugins_are_published() {
    let temp = TempDir::new().unwrap();
    let workspace = temp.path();
    package(workspace, "synth", "synth", "");
    let synth = workspace.join("synth");
    let manifest = fs::read_to_string(synth.join("mmmpm.toml")).unwrap();
    fs::create_dir(synth.join("target")).unwrap();
    build_plugin(&synth.join("target/good.so"), "mimium_plugin_abi");
    build_plugin(&synth.join("target/old.so"), "other_function");
    write(synth.join(".gitignore"), "old.so\n");
    let publish = |target: &str, file: &str| {
        write(synth.join("mmmpm.toml"), &manifest);
        add_plugins(&synth, &[(target, "1", file)]);
        run(workspace, "synth", &["publish", "--dry-run"])
    };
    let text = stdout(publish(HOST_TARGET, "target/good.so"));
    let (archive, plugins) = text.split_once("Native plugins:").unwrap();
    assert!(plugins.contains("target/good.so for"), "{text}");
    assert!(!archive.contains("good.so"), "{text}");

    let error = stderr_of_failure(publish(HOST_TARGET, "target/old.so"));
    assert!(error.contains("does not export"), "{error}");
    let error = stderr_of_failure(publish("x86_64-pc-windows-msvc", "target/good.so"));
    assert!(error.contains("not a shared library for"), "{error}");
    let error = stderr_of_failure(publish("x86_64-linux", "target/good.so"));
    assert!(error.contains("does not know the target"), "{error}");
}

mod with_registry {
    use super::common::registry::TestRegistry;
    use super::common::set_version;
    use super::*;

    /// Publish a version of `my-synth` with a plugin for each ABI, which is the same file.
    fn publish(registry: &TestRegistry, version: &str, abis: &[&str]) {
        let synth = registry.root().join("synth");
        let _ = fs::remove_dir_all(&synth);
        package(registry.root(), "synth", "my-synth", "");
        set_version(registry.root(), "synth", version);
        build_plugin(&synth.join("synth.so"), "mimium_plugin_abi");
        let plugins: Vec<(&str, &str, &str)> = abis
            .iter()
            .map(|abi| (HOST_TARGET, *abi, "synth.so"))
            .collect();
        add_plugins(&synth, &plugins);
        run(registry, "synth", &["publish"]);
    }

    fn command(registry: &TestRegistry, directory: &str, args: &[&str]) -> Output {
        let path = |name: &str| registry.root().join(name).to_str().unwrap().to_string();
        let values = [
            ("HOME", path("home")),
            ("MMMPM_MIMIUM_CLI", path("mimium")),
            ("MMMPM_KEY_FILE", path("keys/alice")),
            ("MMMPM_CACHE_DIR", path("cache")),
            ("MMMPM_KEY_PASSPHRASE", "correct horse".to_string()),
            ("MMMPM_REGISTRY", registry.url.clone()),
        ];
        let envs = values
            .each_ref()
            .map(|(name, value)| (*name, value.as_str()));
        mmmpm(&registry.root().join(directory), args, &envs)
    }

    fn run(registry: &TestRegistry, directory: &str, args: &[&str]) -> String {
        stdout(command(registry, directory, args))
    }

    #[test]
    #[ignore = "needs PostgreSQL"]
    fn matching_plugin_is_installed_from_a_registry() {
        let mut registry = TestRegistry::start("plugins");
        fake_mimium(&registry.root().join("mimium"), "1");
        package(registry.root(), "app", "app", "");
        run(&registry, "app", &["key", "new"]);
        publish(&registry, "0.1.0", &["1", "2"]);
        publish(&registry, "0.1.1", &["2"]);

        // The newest version has no plugin for this system.
        let error = stderr_of_failure(command(
            &registry,
            "app",
            &["add", "my-synth", "^0.1.1", "--allow-plugins"],
        ));
        assert!(
            error.contains("'my-synth' 0.1.1 has no native plugin"),
            "{error}"
        );
        let add = ["add", "my-synth", "^0.1"];
        let error = stderr_of_failure(command(&registry, "app", &add));
        assert!(error.contains("my-synth 0.1.0"), "{error}");
        let manifest = registry.root().join("app/mmmpm.toml");
        assert!(!fs::read_to_string(manifest).unwrap().contains("my-synth"));
        let text = run(&registry, "app", &[&add[..], &["--allow-plugins"]].concat());
        assert!(text.contains("Added my-synth 0.1.0"), "{text}");

        // Everything is in the cache now.
        registry.stop();
        let played = run(&registry, "app", &["play"]);
        let plugins = played_plugins(&played);
        let [(name, plugin)] = plugins.as_slice() else {
            panic!("{plugins:?}");
        };
        assert_eq!(name, "libmimium_my_synth");
        assert_eq!(
            fs::read(plugin).unwrap(),
            fs::read(registry.root().join("synth/synth.so")).unwrap()
        );
        // The package itself has no copy of it.
        let entry = registry.root().join("app/mmmpm_packages/my_synth.mmm");
        let root = entry.canonicalize().unwrap();
        assert!(!root.with_file_name("synth.so").exists());

        // The locked version stays, or nothing is installed.
        fake_mimium(&registry.root().join("mimium"), "3");
        let error = stderr_of_failure(command(&registry, "app", &["install"]));
        assert!(error.contains("The locked version"), "{error}");
    }
}
