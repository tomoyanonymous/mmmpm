//! Tests of packages with native plugins

// Shared libraries are built with the C compiler of a Unix system.
#![cfg(unix)]

mod common;

use common::{
    build_plugin, declare_plugin, fake_mimium, mmmpm, package, plugin_file, stderr_of_failure,
    write,
};
use mmmpm_client::plugin::{HOST_TARGET, PLUGIN_FUNCTIONS};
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
    let synth_file = plugin_file(&workspace.join("synth"));
    write(synth_file.clone(), "");
    declare_plugin(&workspace.join("synth"), "1");
    let app_file = plugin_file(&workspace.join("app"));
    write(app_file.clone(), "");

    // Nothing is installed before the user allows the plugin.
    let error = stderr_of_failure(run(&workspace, "app", &["install"]));
    assert!(error.contains("--allow-plugins"), "{error}");
    assert!(error.contains("synth 0.1.0"), "{error}");
    assert!(!workspace.join("app/mmmpm.lock").exists());
    stdout(run(&workspace, "app", &["install", "--allow-plugins"]));

    // The answer is remembered, but not for another plugin.
    let source = format!("{}/app/app.mmm", workspace.display());
    let synth = ("libmimium_pkg0_synth".to_string(), synth_file);
    let played = stdout(run(&workspace, "app", &["play", "--", "--no-gui"]));
    assert!(
        played.ends_with(&format!(" --no-gui {source}\n")),
        "{played}"
    );
    assert_eq!(played_plugins(&played), std::slice::from_ref(&synth));
    declare_plugin(&workspace.join("app"), "1");
    let error = stderr_of_failure(run(&workspace, "app", &["play"]));
    assert!(error.contains("app 0.1.0 (this project)"), "{error}");
    let played = stdout(run(&workspace, "app", &["play", "--allow-plugins"]));
    let app = ("libmimium_pkg1_app".to_string(), app_file);
    assert_eq!(played_plugins(&played), [synth, app]);
}

#[test]
fn unusable_plugins_are_explained() {
    let temp = TempDir::new().unwrap();
    let workspace = temp.path();
    package(workspace, "app", "app", "synth = { path = \"../synth\" }\n");
    package(workspace, "synth", "synth", "");
    declare_plugin(&workspace.join("synth"), "1");
    let error = || stderr_of_failure(run(workspace, "app", &["install", "--allow-plugins"]));
    assert!(error().contains("Install mimium"), "{}", error());
    fake_mimium(&workspace.join("mimium"), "2");
    let message = error();
    assert!(message.contains("with the plugin ABI '2'"), "{message}");
    assert!(message.contains("with the plugin ABI '1'"), "{message}");
    fake_mimium(&workspace.join("mimium"), "1");
    assert!(
        error().contains("Build it for this system first"),
        "{}",
        error()
    );
    // Older versions of mimium do not know the option.
    write(
        workspace.join("mimium"),
        "#!/bin/sh\necho unknown option >&2\nexit 2\n",
    );
    let message = error();
    assert!(message.contains("newer than 4.1.5"), "{message}");
    assert!(message.contains("unknown option"), "{message}");
}

#[test]
fn names_cannot_forge_the_question() {
    let temp = TempDir::new().unwrap();
    let workspace = temp.path();
    fake_mimium(&workspace.join("mimium"), "1");
    // The name of the directory erases the line in a terminal.
    package(workspace, "synth", "synth", "");
    write(plugin_file(&workspace.join("synth")), "");
    declare_plugin(&workspace.join("synth"), "1");
    fs::rename(workspace.join("synth"), workspace.join("synth\u{1b}[2K")).unwrap();
    let dependency = "synth = { path = \"../synth\\u001b[2K\" }\n";
    package(workspace, "app", "app", dependency);
    let error = stderr_of_failure(run(workspace, "app", &["install"]));
    assert!(error.contains(r"synth\u{1b}[2K"), "{error:?}");
    assert!(!error.contains('\u{1b}'), "{error:?}");

    // The project itself is checked as well.
    package(workspace, "bad", "../bad", "");
    write(plugin_file(&workspace.join("bad")), "");
    declare_plugin(&workspace.join("bad"), "1");
    let error = stderr_of_failure(run(workspace, "bad", &["play", "--allow-plugins"]));
    assert!(error.contains("must contain only"), "{error}");
}

#[test]
fn package_cannot_share_the_module_name_of_the_project() {
    let temp = TempDir::new().unwrap();
    let workspace = temp.path();
    package(
        workspace,
        "app",
        "my-app",
        "my_app = { path = \"../other\" }\n",
    );
    package(workspace, "other", "my_app", "");
    let error = stderr_of_failure(run(workspace, "app", &["install"]));
    assert!(
        error.contains("both use the module name 'my_app'"),
        "{error}"
    );
}

#[test]
fn only_usable_plugins_are_published() {
    let temp = TempDir::new().unwrap();
    let workspace = temp.path();
    package(workspace, "synth", "synth", "");
    let synth = workspace.join("synth");
    declare_plugin(&synth, "1");
    let publish = || run(workspace, "synth", &["publish", "--dry-run"]);
    let error = stderr_of_failure(publish());
    assert!(error.contains("Build it for this system"), "{error}");

    build_plugin(&plugin_file(&synth), &["other_function"]);
    let error = stderr_of_failure(publish());
    assert!(error.contains("does not export"), "{error}");

    build_plugin(&plugin_file(&synth), &PLUGIN_FUNCTIONS);
    let text = stdout(publish());
    let (archive, plugins) = text.split_once("Native plugins").unwrap();
    assert!(plugins.contains(&format!("  {HOST_TARGET} (")), "{text}");
    assert!(plugins.contains("none for "), "{text}");
    assert!(plugins.contains("x86_64-pc-windows-msvc"), "{text}");
    assert!(!archive.contains("synth/"), "{text}");
    assert!(!archive.contains("plugins/"), "{text}");

    // A library for this system in the directory of another one
    let windows = synth.join("plugins/x86_64-pc-windows-msvc/synth.dll");
    fs::create_dir(windows.parent().unwrap()).unwrap();
    fs::copy(plugin_file(&synth), windows).unwrap();
    let error = stderr_of_failure(publish());
    assert!(error.contains("not a shared library for"), "{error}");
}

mod with_registry {
    use super::common::registry::TestRegistry;
    use super::common::set_version;
    use super::*;

    /// Publish a version of `my-synth` with a plugin for this system.
    fn publish(registry: &TestRegistry, version: &str, abi: &str) {
        let synth = registry.root().join("synth");
        let _ = fs::remove_dir_all(&synth);
        package(registry.root(), "synth", "my-synth", "");
        set_version(registry.root(), "synth", version);
        build_plugin(&plugin_file(&synth), &PLUGIN_FUNCTIONS);
        declare_plugin(&synth, abi);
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
        publish(&registry, "0.1.0", "1");
        publish(&registry, "0.1.1", "2");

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
        assert_eq!(name, "libmimium_pkg0_my_synth");
        assert_eq!(
            fs::read(plugin).unwrap(),
            fs::read(plugin_file(&registry.root().join("synth"))).unwrap()
        );
        // The package itself has no copy of it.
        let entry = registry.root().join("app/mmmpm_packages/my_synth.mmm");
        let root = entry.canonicalize().unwrap();
        assert!(!root.with_file_name("plugins").exists());

        // The locked version stays, or nothing is installed.
        fake_mimium(&registry.root().join("mimium"), "3");
        let error = stderr_of_failure(command(&registry, "app", &["install"]));
        assert!(error.contains("The locked version"), "{error}");
    }
}
