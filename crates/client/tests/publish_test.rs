//! Tests of `mmmpm publish`
//!
//! The tests with a registry need PostgreSQL, like the tests of the server.

mod common;

use common::{mmmpm, package, stderr_of_failure, write};
use std::fs;
use std::path::Path;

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
        &format!("assets = [\"kick.wav\"]\n{manifest}"),
    );
    let envs = [("MMMPM_KEY_FILE", "missing")];
    let output = mmmpm(&synth, &["publish", "--dry-run"], &envs);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(output.status.success(), "{text}");
    assert!(text.contains("  synth.mmm\n"), "{text}");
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

fn set_version(root: &Path, directory: &str, version: &str) {
    let path = root.join(directory).join("mmmpm.toml");
    let manifest = fs::read_to_string(&path).unwrap();
    let changed = manifest.replace("version = \"0.1.0\"", &format!("version = \"{version}\""));
    fs::write(path, changed).unwrap();
}

#[cfg(unix)]
mod with_registry {
    use super::common::{mmmpm, package, stderr_of_failure, write};
    use super::set_version;
    use actix_web::{web, App, HttpServer};
    use migration::{Migrator, MigratorTrait};
    use mmmpm_common::api::Work;
    use mmmpm_common::crypto::Digest;
    use mmmpm_common::dsse::Envelope;
    use mmmpm_common::name_record::NameHistory;
    use mmmpm_common::release::{ArtifactKind, VerifiedRelease};
    use mmmpm_server::{configure, Limits, Registry, Storage};
    use sea_orm::{ConnectOptions, ConnectionTrait, Database};
    use serde::de::DeserializeOwned;
    use std::collections::BTreeMap;
    use std::fs;
    use std::io::Read;
    use std::net::TcpListener;
    use std::path::Path;
    use std::process::Output;
    use std::sync::mpsc;
    use std::thread;
    use tempfile::TempDir;

    const LIMITS: Limits = Limits {
        package: 10_000,
        release: 20_000,
    };

    /// Registry on a free port, with a schema of its own in the database
    struct TestRegistry {
        url: String,
        workspace: TempDir,
        stop: Option<actix_web::dev::ServerHandle>,
        thread: Option<thread::JoinHandle<()>>,
    }

    impl TestRegistry {
        fn start(test: &str) -> Self {
            let workspace = tempfile::tempdir().unwrap();
            let storage = workspace.path().join("storage");
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let schema = format!("mmmpm_test_{}_publish_{test}", std::process::id());
            let (sender, receiver) = mpsc::channel();
            let registry_url = url.clone();
            let thread = thread::spawn(move || {
                actix_web::rt::System::new().block_on(async move {
                    let database = std::env::var("MMMPM_TEST_DATABASE_URL").unwrap_or_else(|_| {
                        "postgres://mmmpm:mmmpm_dev_password@localhost:5432/mmmpm_registry"
                            .to_string()
                    });
                    let mut options = ConnectOptions::new(database);
                    options
                        .set_schema_search_path(schema.clone())
                        .max_connections(4);
                    let db = Database::connect(options.clone()).await.unwrap();
                    db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
                        .await
                        .unwrap();
                    Migrator::up(&db, None).await.unwrap();
                    let storage = Storage::open(storage.to_str().unwrap(), []).unwrap();
                    let registry = web::Data::new(
                        Registry::new(db.clone(), registry_url, storage).with_limits(LIMITS),
                    );
                    let server = HttpServer::new(move || {
                        App::new().app_data(registry.clone()).configure(configure)
                    })
                    .workers(1)
                    .disable_signals()
                    .listen(listener)
                    .unwrap()
                    .run();
                    sender.send(server.handle()).unwrap();
                    server.await.unwrap();
                    // Connections that the worker of the server opened belong to its runtime,
                    // which has ended. Waiting for an answer on one of them can take forever.
                    let cleanup = Database::connect(options).await.unwrap();
                    cleanup
                        .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
                        .await
                        .unwrap();
                });
            });
            Self {
                url,
                workspace,
                stop: Some(receiver.recv().unwrap()),
                thread: Some(thread),
            }
        }

        fn root(&self) -> &Path {
            self.workspace.path()
        }

        /// Run mmmpm in a package with the key of `author`.
        fn mmmpm(&self, author: &str, directory: &str, args: &[&str]) -> Output {
            let key = self.root().join("keys").join(author);
            let envs = [
                ("MMMPM_KEY_FILE", key.to_str().unwrap()),
                ("MMMPM_KEY_PASSPHRASE", "correct horse"),
                ("MMMPM_REGISTRY", &self.url),
            ];
            mmmpm(&self.root().join(directory), args, &envs)
        }

        fn succeed(&self, author: &str, directory: &str, args: &[&str]) {
            let output = self.mmmpm(author, directory, args);
            assert!(output.status.success(), "{output:?}");
        }

        fn get(&self, path: &str) -> Vec<u8> {
            let url = format!("{}/v1/{path}", self.url);
            tokio::runtime::Runtime::new().unwrap().block_on(async {
                let response = reqwest::get(url).await.unwrap();
                assert!(response.status().is_success(), "{path}");
                response.bytes().await.unwrap().to_vec()
            })
        }

        fn status(&self, path: &str) -> u16 {
            let url = format!("{}/v1/{path}", self.url);
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(async { reqwest::get(url).await.unwrap().status().as_u16() })
        }

        fn json<T: DeserializeOwned>(&self, path: &str) -> T {
            serde_json::from_slice(&self.get(path)).unwrap()
        }
    }

    impl Drop for TestRegistry {
        fn drop(&mut self) {
            if let Some(handle) = self.stop.take() {
                // The command is sent right away. The future only waits for the end.
                drop(handle.stop(false));
            }
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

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
            &format!("mimium = \">=4.1\"\nassets = [\"samples\"]\n{manifest}"),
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
}
