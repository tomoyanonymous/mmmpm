//! Tests of `mmmpm add` and `mmmpm install` with a registry

// The server and its database driver are not built on Windows.
#![cfg(unix)]

mod common;

use common::registry::TestRegistry;
use common::{package, set_version, stderr_of_failure, write};
use mmmpm_common::api::Work;
use mmmpm_common::dsse::Envelope;
use mmmpm_common::name_record::NameRecord;
use mmmpm_common::PackageLock;
use std::fs;
use std::path::PathBuf;

/// Registry with `my-synth`, which has an asset and depends on `my-reverb`
fn registry_with_synth(test: &str) -> TestRegistry {
    let registry = TestRegistry::start(test);
    let root = registry.root();
    package(root, "reverb", "my-reverb", "");
    package(root, "synth", "my-synth", "my-reverb = \"^0.1\"\n");
    let manifest = fs::read_to_string(root.join("synth/mmmpm.toml")).unwrap();
    write(
        root.join("synth/mmmpm.toml"),
        &format!("assets = [\"samples\"]\n{manifest}"),
    );
    write(root.join("synth/samples/kick.wav"), "kick");
    package(root, "app", "app", "");
    registry.succeed("alice", "synth", &["key", "new"]);
    registry.succeed("alice", "reverb", &["publish"]);
    registry.succeed("alice", "synth", &["publish"]);
    registry
}

fn publish_reverb(registry: &TestRegistry, version: &str) {
    let manifest = registry.root().join("reverb/mmmpm.toml");
    fs::remove_file(manifest).unwrap();
    package(registry.root(), "reverb", "my-reverb", "");
    set_version(registry.root(), "reverb", version);
    registry.succeed("alice", "reverb", &["publish"]);
}

fn lock(registry: &TestRegistry) -> PackageLock {
    let lock = fs::read_to_string(registry.root().join("app/mmmpm.lock")).unwrap();
    toml::from_str(&lock).unwrap()
}

fn locked_versions(registry: &TestRegistry) -> Vec<String> {
    lock(registry)
        .packages
        .iter()
        .map(|package| format!("{} {}", package.name, package.version))
        .collect()
}

fn set_dependencies(registry: &TestRegistry, dependencies: &str) {
    package(registry.root(), "app", "app", dependencies);
}

#[test]
#[ignore = "needs PostgreSQL"]
fn added_package_is_installed_with_its_dependencies() {
    let mut registry = registry_with_synth("add");
    registry.succeed("bob", "app", &["add", "my-synth"]);

    let app = registry.root().join("app");
    let manifest = fs::read_to_string(app.join("mmmpm.toml")).unwrap();
    assert!(manifest.contains("my-synth = \"^0.1.0\""), "{manifest}");
    assert_eq!(
        locked_versions(&registry),
        ["my-reverb 0.1.0", "my-synth 0.1.0"]
    );
    let entry: PathBuf = fs::canonicalize(app.join("mmmpm_packages/my_synth.mmm")).unwrap();
    let sample = entry.parent().unwrap().join("samples/kick.wav");
    assert_eq!(fs::read_to_string(sample).unwrap(), "kick");

    // The lock file keeps the versions, and what is in the cache needs no registry.
    publish_reverb(&registry, "0.1.1");
    registry.succeed("bob", "app", &["install"]);
    let before = lock(&registry);
    assert_eq!(
        locked_versions(&registry),
        ["my-reverb 0.1.0", "my-synth 0.1.0"]
    );
    registry.stop();
    fs::remove_dir_all(app.join("mmmpm_packages")).unwrap();
    registry.succeed("bob", "app", &["install"]);
    assert!(app.join("mmmpm_packages/my_reverb.mmm").exists());
    assert_eq!(lock(&registry), before);

    fs::remove_dir_all(registry.root().join("cache")).unwrap();
    let error = stderr_of_failure(registry.mmmpm("bob", "app", &["install"]));
    assert!(error.contains("Failed to reach the registry"), "{error}");
}

#[test]
#[ignore = "needs PostgreSQL"]
fn versions_follow_the_requirements() {
    let registry = registry_with_synth("versions");
    publish_reverb(&registry, "0.1.1");
    publish_reverb(&registry, "0.2.0");
    // `my-synth` accepts only 0.1.
    set_dependencies(&registry, "my-reverb = \"*\"\nmy-synth = \"*\"\n");
    registry.succeed("bob", "app", &["install"]);
    assert_eq!(
        locked_versions(&registry),
        ["my-reverb 0.1.1", "my-synth 0.1.0"]
    );

    set_dependencies(&registry, "my-reverb = \"^0.2\"\nmy-synth = \"*\"\n");
    let error = stderr_of_failure(registry.mmmpm("bob", "app", &["install"]));
    assert!(error.contains("'my-synth' needs 'my-reverb'"), "{error}");

    set_dependencies(&registry, "my-synth = \"^3\"\n");
    let error = stderr_of_failure(registry.mmmpm("bob", "app", &["install"]));
    assert!(error.contains("newest one is 0.1.0"), "{error}");

    set_dependencies(&registry, "");
    let error = stderr_of_failure(registry.mmmpm("bob", "app", &["add", "unknown-name"]));
    assert!(
        error.contains("'unknown-name' is not registered"),
        "{error}"
    );
}

#[test]
#[ignore = "needs PostgreSQL"]
fn yanked_version_is_only_used_if_it_is_locked() {
    let registry = registry_with_synth("yank");
    publish_reverb(&registry, "0.1.1");
    registry.succeed("bob", "app", &["add", "my-reverb"]);
    let foreign = registry.mmmpm("bob", "app", &["yank", "my-reverb", "0.1.1"]);
    assert!(!foreign.status.success());
    registry.succeed("bob", "app", &["key", "new"]);
    let error = stderr_of_failure(registry.mmmpm("bob", "app", &["yank", "my-reverb", "0.1.1"]));
    assert!(error.contains("belongs to someone else"), "{error}");
    registry.succeed("alice", "reverb", &["yank", "my-reverb", "0.1.1"]);

    registry.succeed("bob", "app", &["install"]);
    assert_eq!(locked_versions(&registry), ["my-reverb 0.1.1"]);
    set_dependencies(&registry, "my-reverb = \"^0.1\"\n");
    registry.succeed("bob", "app", &["update"]);
    assert_eq!(locked_versions(&registry), ["my-reverb 0.1.0"]);

    registry.succeed("alice", "reverb", &["yank", "my-reverb", "0.1.1", "--undo"]);
    registry.succeed("bob", "app", &["update"]);
    assert_eq!(locked_versions(&registry), ["my-reverb 0.1.1"]);
}

#[test]
#[ignore = "needs PostgreSQL"]
fn request_for_a_name_changes_nothing_by_itself() {
    let registry = registry_with_synth("request_reset");
    registry.succeed("bob", "app", &["key", "new"]);
    let error =
        stderr_of_failure(registry.mmmpm("alice", "app", &["key", "request-reset", "my-synth"]));
    assert!(error.contains("already belongs to your key"), "{error}");
    let output = registry.mmmpm("bob", "app", &["key", "request-reset", "my-synth"]);
    assert!(output.status.success(), "{output:?}");
    let envelope: Envelope = serde_json::from_slice(&output.stdout).unwrap();
    let request = envelope
        .open::<NameRecord>()
        .unwrap()
        .parse_unverified()
        .unwrap();
    let work: Work = registry.json("works/my-synth");
    assert!(request.reset);
    assert_eq!(request.previous, Some(work.owner));
}

#[test]
#[ignore = "needs PostgreSQL"]
fn update_stays_within_the_requirements() {
    let registry = registry_with_synth("update");
    let update = |args: &[&str]| {
        let output = registry.mmmpm("bob", "app", &[&["update"], args].concat());
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    set_dependencies(&registry, "my-reverb = \"^0.1\"\nmy-synth = \"^0.1\"\n");
    // Without a lock file, this is an installation.
    assert_eq!(update(&[]), "Added my-reverb 0.1.0\nAdded my-synth 0.1.0\n");
    publish_reverb(&registry, "0.1.1");
    publish_reverb(&registry, "0.2.0");

    assert_eq!(update(&["my-synth"]), "Everything is up to date\n");
    assert_eq!(update(&["my-reverb"]), "Updated my-reverb 0.1.0 -> 0.1.1\n");
    assert_eq!(
        locked_versions(&registry),
        ["my-reverb 0.1.1", "my-synth 0.1.0"]
    );
    publish_reverb(&registry, "0.1.2");
    assert_eq!(update(&[]), "Updated my-reverb 0.1.1 -> 0.1.2\n");

    // The locked version of another package gives way to the new version.
    publish_reverb(&registry, "0.1.3");
    let manifest = registry.root().join("synth/mmmpm.toml");
    let content = fs::read_to_string(&manifest).unwrap();
    write(manifest, &content.replace("\"^0.1\"", "\"^0.1.3\""));
    set_version(registry.root(), "synth", "0.1.1");
    registry.succeed("alice", "synth", &["publish"]);
    assert_eq!(
        update(&["my-synth"]),
        "Updated my-reverb 0.1.2 -> 0.1.3\nUpdated my-synth 0.1.0 -> 0.1.1\n"
    );
}

#[test]
#[ignore = "needs PostgreSQL"]
fn package_has_one_source() {
    let registry = registry_with_synth("sources");
    set_dependencies(
        &registry,
        "my-synth = \"^0.1\"\nmy-reverb = { path = \"../reverb\" }\n",
    );
    let error = stderr_of_failure(registry.mmmpm("bob", "app", &["install"]));
    assert!(
        error.contains("Conflicting sources for 'my-reverb'"),
        "{error}"
    );

    // A local package can need packages from the registry.
    package(registry.root(), "local", "local", "my-reverb = \"^0.1\"\n");
    set_dependencies(&registry, "local = { path = \"../local\" }\n");
    registry.succeed("bob", "app", &["install"]);
    assert_eq!(
        locked_versions(&registry),
        ["local 0.1.0", "my-reverb 0.1.0"]
    );
}

#[test]
#[ignore = "needs PostgreSQL"]
fn changed_content_is_not_installed() {
    let registry = registry_with_synth("content");
    let files = registry.root().join("storage/sha256");
    let archives: Vec<PathBuf> = fs::read_dir(files)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| fs::read(path).unwrap() != b"kick")
        .collect();
    assert_eq!(archives.len(), 2);
    archives.iter().for_each(|path| {
        let mut content = fs::read(path).unwrap();
        let middle = content.len() / 2;
        content[middle] ^= 1;
        fs::write(path, content).unwrap();
    });
    let error = stderr_of_failure(registry.mmmpm("bob", "app", &["add", "my-synth"]));
    assert!(error.contains("wrong content"), "{error}");
    let cached = fs::read_dir(registry.root().join("cache/registry")).unwrap();
    assert_eq!(cached.count(), 0);
    assert!(!registry.root().join("app/mmmpm.lock").exists());
}

#[test]
#[ignore = "needs PostgreSQL"]
fn new_owner_is_not_accepted_silently() {
    let registry = registry_with_synth("new_owner");
    registry.succeed("bob", "app", &["add", "my-reverb"]);
    let path = registry.root().join("app/mmmpm.lock");
    let content = fs::read_to_string(&path).unwrap();
    let (_, pin) = lock(&registry)
        .registry_packages()
        .map(|(package, pin)| (package.name.clone(), *pin))
        .next()
        .unwrap();
    // As if the name had belonged to someone else at the first installation
    let other = pin.release.to_string();
    fs::write(&path, content.replace(&pin.owner.to_string(), &other)).unwrap();
    publish_reverb(&registry, "0.2.0");
    let changed = fs::read_to_string(&path).unwrap();
    [
        ["add", "my-reverb"].as_slice(),
        &["update"],
        &["update", "my-reverb"],
    ]
    .iter()
    .for_each(|args| {
        let error = stderr_of_failure(registry.mmmpm("bob", "app", args));
        assert!(error.contains("owner of a package changed"), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), changed);
    });

    // Without a new version, the pinned release is still what it was.
    registry.succeed("bob", "app", &["install"]);
    assert_eq!(locked_versions(&registry), ["my-reverb 0.1.0"]);
}
