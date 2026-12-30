//! Tests for packages that need certain versions of mimium

#![cfg(unix)]

mod common;

use common::{fake_mimium, mmmpm, package, require_mimium, stderr_of_failure, write};
use std::fs;
use std::path::Path;
use std::process::Output;
use tempfile::TempDir;

fn install(workspace: &Path) -> Output {
    let mimium = workspace.join("mimium");
    mmmpm(
        &workspace.join("app"),
        &["install"],
        &[("MMMPM_MIMIUM_CLI", mimium.to_str().unwrap())],
    )
}

#[test]
fn requirement_of_project_and_local_packages_is_checked() {
    let temp = TempDir::new().unwrap();
    let workspace = temp.path();
    package(workspace, "app", "app", "synth = { path = \"../synth\" }\n");
    package(workspace, "synth", "synth", "");
    require_mimium(&workspace.join("synth"), ">=4.3");

    // Packages can be installed before mimium, but a selected executable has to exist.
    let error = stderr_of_failure(install(workspace));
    assert!(error.contains("not found. Install mimium"), "{error}");
    let empty = workspace.to_str().unwrap();
    let output = mmmpm(
        &workspace.join("app"),
        &["install"],
        &[("PATH", empty), ("HOME", empty)],
    );
    assert!(output.status.success(), "{output:?}");
    fs::remove_file(workspace.join("app/mmmpm.lock")).unwrap();

    fake_mimium(&workspace.join("mimium"), "1");
    let error = stderr_of_failure(install(workspace));
    assert!(
        error.contains("'synth' 0.1.0 needs mimium >=4.3, but the installed version is 4.2.0"),
        "{error}"
    );
    assert!(!workspace.join("app/mmmpm.lock").exists());

    package(workspace, "synth", "synth", "");
    require_mimium(&workspace.join("synth"), ">=4.2");
    assert!(install(workspace).status.success());
    require_mimium(&workspace.join("app"), "^3");
    let error = stderr_of_failure(install(workspace));
    assert!(error.contains("'app' 0.1.0 needs mimium ^3"), "{error}");
}

#[test]
fn mimium_is_only_asked_if_a_package_has_a_requirement() {
    let temp = TempDir::new().unwrap();
    let workspace = temp.path();
    package(workspace, "app", "app", "");
    fake_mimium(&workspace.join("mimium"), "1");
    write(
        workspace.join("mimium"),
        "#!/bin/sh\necho unknown\necho broken library >&2\n",
    );
    assert!(install(workspace).status.success());
    require_mimium(&workspace.join("app"), ">=4.2");
    let error = stderr_of_failure(install(workspace));
    assert!(error.contains("did not print a version"), "{error}");
    assert!(error.contains("broken library"), "{error}");
}

mod with_registry {
    use super::common::registry::TestRegistry;
    use super::common::set_version;
    use super::*;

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
        let output = command(registry, directory, args);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    #[test]
    #[ignore = "needs PostgreSQL"]
    fn newest_version_for_the_installed_mimium_is_selected() {
        let registry = TestRegistry::start("mimium_version");
        let root = registry.root();
        package(root, "app", "app", "");
        run(&registry, "app", &["key", "new"]);
        [("0.1.0", ">=4.1"), ("0.1.1", ">=4.3")]
            .iter()
            .for_each(|(version, mimium)| {
                package(root, "synth", "synth", "");
                set_version(root, "synth", version);
                require_mimium(&root.join("synth"), mimium);
                run(&registry, "synth", &["publish"]);
            });
        fake_mimium(&root.join("mimium"), "1");
        let text = run(&registry, "app", &["add", "synth"]);
        assert!(text.contains("Added synth 0.1.0"), "{text}");
        let manifest = || fs::read_to_string(root.join("app/mmmpm.toml")).unwrap();
        assert!(manifest().contains("synth = \"^0.1.0\""), "{}", manifest());
        let error = stderr_of_failure(command(&registry, "app", &["add", "synth", "^0.1.1"]));
        assert!(
            error.contains("'synth' 0.1.1 needs mimium >=4.3"),
            "{error}"
        );

        // With a newer mimium, the locked version stays until the package is added again.
        write(root.join("mimium"), "#!/bin/sh\necho mimium-cli 4.3.0\n");
        let text = run(&registry, "app", &["install"]);
        assert!(text.contains("synth 0.1.0"), "{text}");
        let text = run(&registry, "app", &["add", "synth"]);
        assert!(text.contains("Added synth 0.1.1"), "{text}");
        assert!(manifest().contains("synth = \"^0.1.1\""), "{}", manifest());

        // The lock file stays in use, or nothing is installed.
        let old = "#!/bin/sh\necho mimium-cli 4.0.0\n";
        write(root.join("mimium"), old);
        let error = stderr_of_failure(command(&registry, "app", &["install"]));
        assert!(error.contains("The locked version"), "{error}");
        assert!(error.contains("installed version is 4.0.0"), "{error}");
    }
}
