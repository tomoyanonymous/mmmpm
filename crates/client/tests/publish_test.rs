//! Tests of `mmmpm publish`
//!
//! The tests with a registry need PostgreSQL, like the tests of the server.

mod common;

use common::{mmmpm, package, set_version, stderr_of_failure, write};
use std::fs;
use std::path::PathBuf;

fn append(path: PathBuf, text: &str) {
    let current = fs::read_to_string(&path).unwrap();
    write(path, &format!("{current}{text}"));
}

#[test]
fn dry_run_lists_files_without_key_or_registry() {
    let temp = tempfile::tempdir().unwrap();
    package(temp.path(), "synth", "synth", "");
    let synth = temp.path().join("synth");
    write(synth.join(".gitignore"), "render.wav\n");
    write(synth.join("render.wav"), "ignored");
    write(synth.join("kick.wav"), "asset");
    let manifest = fs::read_to_string(synth.join("mmmpm.toml")).unwrap();
    write(
        synth.join("mmmpm.toml"),
        &format!(
            "assets = [\"kick.wav\"]\n{}",
            manifest.replace("[\"a\"]", "[\"Bob\", \"Some Model 1\"]")
        ),
    );
    append(
        synth.join("mmmpm.toml"),
        "\n[ai]\ncode = [\"Some Model 1\"]\n",
    );
    let envs = [("MMMPM_KEY_FILE", "missing")];
    let output = mmmpm(&synth, &["publish", "--dry-run"], &envs);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(output.status.success(), "{text}");
    assert!(text.contains("  synth.mmm\n"), "{text}");
    assert!(text.contains("Authors: Bob, Some Model 1\n"), "{text}");
    assert!(
        text.contains("Use of AI: code with Some Model 1; samples not declared\n"),
        "{text}"
    );
    assert!(text.contains("  kick.wav (5 bytes)\n"), "{text}");
    assert!(!text.contains("render.wav"), "{text}");
}

#[test]
fn incomplete_packages_are_refused() {
    let temp = tempfile::tempdir().unwrap();
    package(temp.path(), "a", "a", "b = { path = \"../b\" }\n");
    package(temp.path(), "b", "b", "");
    let publish = |directory: &str| {
        let directory = temp.path().join(directory);
        stderr_of_failure(mmmpm(&directory, &["publish", "--dry-run"], &[]))
    };
    let error = publish("a");
    assert!(error.contains("same registry"), "{error}");

    write(temp.path().join("b/.gitignore"), "b.mmm\n");
    let error = publish("b");
    assert!(error.contains("entry file 'b.mmm'"), "{error}");
    write(temp.path().join("b/.gitignore"), "mmmpm.toml\n");
    let error = publish("b");
    assert!(error.contains("mmmpm.toml is not among"), "{error}");
    write(temp.path().join("b/.gitignore"), "");
    set_version(temp.path(), "b", &format!("1.0.0-{}", "a".repeat(200)));
    let error = publish("b");
    assert!(error.contains("at most 128"), "{error}");
}

#[cfg(unix)]
mod with_registry {
    use super::append;
    use super::common::registry::TestRegistry;
    use super::common::{package, set_version, stderr_of_failure, write};
    use mmmpm_common::api::Work;
    use mmmpm_common::crypto::Digest;
    use mmmpm_common::dsse::Envelope;
    use mmmpm_common::name_record::NameHistory;
    use mmmpm_common::release::{ArtifactKind, VerifiedRelease};
    use mmmpm_common::types::AiUse;
    use std::collections::BTreeMap;
    use std::fs;
    use std::io::Read;

    fn unpack(archive: &[u8]) -> BTreeMap<String, String> {
        tar::Archive::new(flate2::read::GzDecoder::new(archive))
            .entries()
            .unwrap()
            .map(|entry| {
                let mut entry = entry.unwrap();
                let path = entry.path().unwrap().to_str().unwrap().to_string();
                let mut content = String::new();
                entry.read_to_string(&mut content).unwrap();
                (path, content)
            })
            .collect()
    }

    #[test]
    #[ignore = "needs PostgreSQL"]
    fn published_package_is_complete_and_signed() {
        let registry = TestRegistry::start("complete");
        let root = registry.root();
        package(root, "reverb", "my-reverb", "");
        package(root, "synth", "my-synth", "my-reverb = \"^0.1\"\n");
        let manifest = fs::read_to_string(root.join("synth/mmmpm.toml")).unwrap();
        write(
            root.join("synth/mmmpm.toml"),
            &format!(
                "mimium = \">=4.1\"\nsamples_license = \"CC-BY-4.0\"\nassets = [\"samples\"]\n{}",
                manifest.replace("[\"a\"]", "[\"Some Model 1\", \"Bob\"]")
            ),
        );
        append(
            root.join("synth/mmmpm.toml"),
            "\n[ai]\ncode = [\"Some Model 1\"]\nsamples = []\n",
        );
        write(root.join("synth/samples/雨.wav"), "rain");
        write(root.join("synth/samples/copy of 雨.wav"), "rain");

        registry.succeed("alice", "synth", &["key", "new"]);
        // The dependency has to be published first.
        let error = stderr_of_failure(registry.mmmpm("alice", "synth", &["publish"]));
        assert!(error.contains("'my-reverb' is not registered"), "{error}");
        assert_eq!(registry.status("works/my-synth"), 404);
        registry.succeed("alice", "reverb", &["publish"]);
        registry.succeed("alice", "synth", &["publish"]);

        let records: Vec<Envelope> = registry.json("works/my-synth/records");
        let history = NameHistory::verify(&registry.url, "my-synth", &records).unwrap();
        let work: Work = registry.json("works/my-synth");
        let envelope: Envelope = registry.json(&format!("releases/{}", work.releases[0].digest));
        let verified = VerifiedRelease::verify(&envelope, &history).unwrap();
        let release = verified.release();
        assert_eq!(release.version.to_string(), "0.1.0");
        assert_eq!(release.dependencies[0].name, "my-reverb");
        assert_eq!(release.mimium_req, Some(">=4.1".parse().unwrap()));
        assert_eq!(release.metadata.authors, ["Some Model 1", "Bob"]);
        assert_eq!(release.metadata.license, "MIT");
        assert_eq!(
            release.metadata.samples_license.as_deref(),
            Some("CC-BY-4.0")
        );
        assert_eq!(
            release.metadata.ai,
            Some(AiUse {
                code: Some(vec!["Some Model 1".to_string()]),
                samples: Some(vec![]),
            })
        );

        let archive = registry.get(&format!("blobs/{}", verified.package().digest));
        assert_eq!(Digest::of(&archive), verified.package().digest);
        let files = unpack(&archive);
        assert_eq!(
            files.keys().collect::<Vec<_>>(),
            ["mmmpm.toml", "synth.mmm"]
        );
        assert_eq!(files["synth.mmm"], "pub fn value(){ 1.0 }\n");
        let assets: Vec<_> = release
            .artifacts
            .iter()
            .filter(|artifact| artifact.kind == ArtifactKind::Asset)
            .map(|artifact| (artifact.path.as_deref().unwrap(), artifact.digest))
            .collect();
        let rain = Digest::of(b"rain");
        assert_eq!(
            assets,
            [("samples/copy of 雨.wav", rain), ("samples/雨.wav", rain)]
        );
        assert_eq!(registry.get(&format!("blobs/{rain}")), b"rain");
    }

    #[test]
    #[ignore = "needs PostgreSQL"]
    fn only_the_owner_publishes_new_versions() {
        let registry = TestRegistry::start("owner");
        package(registry.root(), "synth", "my-synth", "");
        registry.succeed("alice", "synth", &["key", "new"]);
        registry.succeed("mallory", "synth", &["key", "new"]);
        registry.succeed("alice", "synth", &["publish"]);

        let error = stderr_of_failure(registry.mmmpm("alice", "synth", &["publish"]));
        assert!(error.contains("already published"), "{error}");
        set_version(registry.root(), "synth", "0.1.0+build");
        let error = stderr_of_failure(registry.mmmpm("alice", "synth", &["publish"]));
        assert!(error.contains("already published"), "{error}");
        let manifest = registry.root().join("synth/mmmpm.toml");
        let text = fs::read_to_string(&manifest).unwrap();
        fs::write(&manifest, text.replace("0.1.0+build", "0.2.0")).unwrap();
        let error = stderr_of_failure(registry.mmmpm("mallory", "synth", &["publish"]));
        assert!(error.contains("belongs to someone else"), "{error}");
        registry.succeed("alice", "synth", &["publish"]);

        let work: Work = registry.json("works/my-synth");
        assert_eq!(work.releases.len(), 2);
    }

    #[test]
    #[ignore = "needs PostgreSQL"]
    fn refused_release_does_not_register_the_name() {
        let registry = TestRegistry::start("limits");
        let root = registry.root();
        package(root, "synth", "my-synth", "");
        registry.succeed("alice", "synth", &["key", "new"]);
        let manifest = fs::read_to_string(root.join("synth/mmmpm.toml")).unwrap();
        write(
            root.join("synth/mmmpm.toml"),
            &format!("assets = [\"samples\"]\n{manifest}"),
        );
        write(root.join("synth/samples/long.wav"), &"a".repeat(20_000));
        let error = stderr_of_failure(registry.mmmpm("alice", "synth", &["publish"]));
        assert!(error.contains("at most 20000 bytes"), "{error}");

        fs::remove_file(root.join("synth/samples/long.wav")).unwrap();
        (0..1500).for_each(|i| write(root.join(format!("synth/samples/{i}.wav")), &i.to_string()));
        let error = stderr_of_failure(registry.mmmpm("alice", "synth", &["publish"]));
        assert!(error.contains("signed list of files"), "{error}");
        assert_eq!(registry.status("works/my-synth"), 404);
    }

    #[test]
    #[ignore = "needs PostgreSQL"]
    fn new_key_is_confirmed_in_the_browser() {
        let registry = TestRegistry::start_with_confirmation("confirm");
        package(registry.root(), "synth", "synth", "");
        registry.succeed("alice", "synth", &["key", "new"]);
        // Without a terminal, mmmpm does not wait.
        let error = stderr_of_failure(registry.mmmpm("alice", "synth", &["publish"]));
        let page = format!("{}/confirm", registry.url);
        let start = error.find(&page).expect(&error);
        let url = error[start..].split([',', ' ']).next().unwrap();
        let query = url.split_once("?key=").unwrap().1;
        let (key, signature) = query.split_once("&signature=").unwrap();
        assert_eq!(registry.status("works/synth"), 404);

        let form = [
            ("key", key),
            ("cf-turnstile-response", "token"),
            ("signature", signature),
            ("agree", "yes"),
        ];
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let client = reqwest::Client::new();
            let answer = client.post(&page).form(&form).send().await.unwrap();
            assert!(answer.status().is_success(), "{answer:?}");
        });
        registry.succeed("alice", "synth", &["publish"]);
    }
}
