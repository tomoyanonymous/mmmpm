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

#[cfg(unix)]
mod with_registry {
    use super::common::registry::TestRegistry;
    use super::common::{package, set_version, stderr_of_failure};
    use std::fs;

    /// Registry with two packages of alice
    fn start(test: &str) -> TestRegistry {
        let registry = TestRegistry::start(test);
        package(registry.root(), "reverb", "my-reverb", "");
        package(registry.root(), "synth", "my-synth", "");
        registry.succeed("alice", "synth", &["key", "new"]);
        registry.succeed("alice", "reverb", &["publish"]);
        registry.succeed("alice", "synth", &["publish"]);
        registry
    }

    fn stdout(registry: &TestRegistry, author: &str, args: &[&str]) -> String {
        let output = registry.mmmpm(author, "synth", args);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn key_of(registry: &TestRegistry, author: &str) -> String {
        stdout(registry, author, &["key", "show"])
            .trim()
            .to_string()
    }

    fn failure(registry: &TestRegistry, author: &str, args: &[&str]) -> String {
        stderr_of_failure(registry.mmmpm(author, "synth", args))
    }

    #[test]
    #[ignore = "needs PostgreSQL"]
    fn owners_add_and_remove_other_keys() {
        let registry = start("owners");
        registry.succeed("bob", "synth", &["key", "new"]);
        let (alice, bob) = (key_of(&registry, "alice"), key_of(&registry, "bob"));
        set_version(registry.root(), "synth", "0.2.0");
        let error = failure(&registry, "bob", &["key", "add", "my-synth", &bob]);
        assert!(error.contains("does not belong to the key"), "{error}");
        let error = failure(&registry, "alice", &["key", "add", "unknown", &bob]);
        assert!(error.contains("'unknown' is not registered"), "{error}");

        let added = stdout(&registry, "alice", &["key", "add", "my-synth", &bob]);
        assert!(added.contains(&format!("{alice} (yours)\n")), "{added}");
        assert!(added.contains(&format!("{bob}\n")), "{added}");
        let error = failure(&registry, "alice", &["key", "add", "my-synth", &bob]);
        assert!(error.contains("already belongs"), "{error}");
        registry.succeed("bob", "synth", &["publish"]);

        let error = failure(&registry, "alice", &["key", "remove", "my-synth", &alice]);
        assert!(error.contains("your own key"), "{error}");
        registry.succeed("alice", "synth", &["key", "remove", "my-synth", &bob]);
        set_version(registry.root(), "synth", "0.3.0");
        let error = failure(&registry, "bob", &["publish"]);
        assert!(error.contains("belongs to someone else"), "{error}");
        // Without a key, everyone can still look up the owners.
        let listed = stdout(&registry, "nobody", &["key", "list", "my-synth"]);
        assert!(listed.ends_with(&format!("\n  {alice}\n")), "{listed}");
    }

    #[test]
    #[ignore = "needs PostgreSQL"]
    fn rotated_key_replaces_the_old_one() {
        let registry = start("rotate");
        let keys = registry.root().join("keys");
        let old = key_of(&registry, "alice");
        let backup = keys.join(format!("alice.old-{}", &old["ed25519:".len()..][..8]));

        // A wrong name is noticed before anything changes.
        let rotate = ["key", "rotate", "my-reverb", "unknown"];
        let error = failure(&registry, "alice", &rotate);
        assert!(error.contains("'unknown' is not registered"), "{error}");
        assert_eq!(fs::read_dir(&keys).unwrap().count(), 1);

        registry.succeed("alice", "synth", &["key", "rotate", "my-reverb"]);
        let new = key_of(&registry, "alice");
        assert_ne!(new, old);
        assert!(backup.exists());
        assert!(!keys.join("alice.new").exists());
        set_version(registry.root(), "reverb", "0.2.0");
        registry.succeed("alice", "reverb", &["publish"]);
        let listed = stdout(&registry, "alice", &["key", "list", "my-reverb"]);
        assert!(!listed.contains(&old), "{listed}");

        // The other package still belongs to the old key, until it is rotated too.
        set_version(registry.root(), "synth", "0.2.0");
        let error = failure(&registry, "alice", &["publish"]);
        assert!(error.contains("belongs to someone else"), "{error}");
        let from = backup.to_str().unwrap();
        let rotate = ["key", "rotate", "my-synth", "my-reverb", "--from", from];
        let output = stdout(&registry, "alice", &rotate);
        assert!(
            output.contains("'my-reverb' has the new key already"),
            "{output}"
        );
        assert_eq!(key_of(&registry, "alice"), new);
        registry.succeed("alice", "synth", &["publish"]);
    }

    #[test]
    #[ignore = "needs PostgreSQL"]
    fn rotation_keeps_other_owners_and_warns_about_them() {
        let registry = start("shared");
        registry.succeed("bob", "synth", &["key", "new"]);
        let bob = key_of(&registry, "bob");
        registry.succeed("alice", "synth", &["key", "add", "my-synth", &bob]);
        let output = stdout(
            &registry,
            "alice",
            &["key", "rotate", "my-synth", "my-reverb"],
        );
        assert!(
            output.contains("Other keys can still publish my-synth."),
            "{output}"
        );
        let listed = stdout(&registry, "alice", &["key", "list", "my-synth"]);
        assert!(listed.contains(&bob), "{listed}");
    }

    /// The registry refuses the change of one package, because its keys changed too often.
    #[test]
    #[ignore = "needs PostgreSQL"]
    fn refused_package_does_not_stop_the_others() {
        let registry = start("refused");
        let other = "ed25519:d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
        (0..5).for_each(|_| {
            registry.succeed("alice", "synth", &["key", "add", "my-synth", other]);
            registry.succeed("alice", "synth", &["key", "remove", "my-synth", other]);
        });
        let old = key_of(&registry, "alice");
        let error = failure(&registry, "alice", &["key", "rotate", "my-synth"]);
        assert!(error.contains("No package has the new key"), "{error}");
        assert_eq!(key_of(&registry, "alice"), old);

        let error = failure(
            &registry,
            "alice",
            &["key", "rotate", "my-synth", "my-reverb"],
        );
        assert!(
            error.contains("mmmpm key rotate my-synth --from"),
            "{error}"
        );
        assert_ne!(key_of(&registry, "alice"), old);
        set_version(registry.root(), "reverb", "0.2.0");
        registry.succeed("alice", "reverb", &["publish"]);
    }

    /// The first attempt stopped after it changed one of two packages.
    #[test]
    #[ignore = "needs PostgreSQL"]
    fn interrupted_rotation_continues_with_the_same_key() {
        let registry = start("interrupted");
        registry.succeed("alice.new", "synth", &["key", "new"]);
        let new = key_of(&registry, "alice.new");
        let old = key_of(&registry, "alice");
        registry.succeed("alice", "synth", &["key", "add", "my-synth", &new]);
        registry.succeed("alice.new", "synth", &["key", "remove", "my-synth", &old]);
        // The old key was copied already, too.
        let keys = registry.root().join("keys");
        let backup = keys.join(format!("alice.old-{}", &old["ed25519:".len()..][..8]));
        fs::copy(keys.join("alice"), backup).unwrap();

        registry.succeed(
            "alice",
            "synth",
            &["key", "rotate", "my-reverb", "my-synth"],
        );
        assert_eq!(key_of(&registry, "alice"), new);
        ["my-reverb", "my-synth"].iter().for_each(|name| {
            let listed = stdout(&registry, "alice", &["key", "list", name]);
            assert!(
                listed.ends_with(&format!("\n  {new} (yours)\n")),
                "{listed}"
            );
        });
    }
}
