//! Registry that runs during a test. It needs PostgreSQL, like the tests of the server.

use super::mmmpm;
use actix_web::{web, App, HttpServer};
use migration::{Migrator, MigratorTrait};
use mmmpm_server::{configure, Limits, Policy, Protection, Registry, Storage, Turnstile};
use sea_orm::{ConnectOptions, ConnectionTrait, Database};
use serde::de::DeserializeOwned;
use std::net::TcpListener;
use std::path::Path;
use std::process::Output;
use std::sync::mpsc;
use std::thread;
use tempfile::TempDir;

/// Policy of a registry with confirmation
pub const POLICY: &str = "Be nice";

const LIMITS: Limits = Limits {
    package: 10_000,
    release: 20_000,
};

/// Registry on a free port, with a schema of its own in the database
pub struct TestRegistry {
    pub url: String,
    workspace: TempDir,
    stop: Option<actix_web::dev::ServerHandle>,
    thread: Option<thread::JoinHandle<()>>,
}

impl TestRegistry {
    pub fn start(test: &str) -> Self {
        Self::start_with(test, |_| Protection::default())
    }

    /// Registry in which a person has to confirm new keys. Every answer is right.
    pub fn start_with_confirmation(test: &str) -> Self {
        Self::start_with(test, |url| Protection {
            turnstile: Some(
                Turnstile::new("site", "secret")
                    .unwrap()
                    .with_verify_url(format!("{url}/verify")),
            ),
            policy: Some(Policy::new("1", POLICY)),
            ..Protection::default()
        })
    }

    fn start_with(test: &str, protection: impl FnOnce(&str) -> Protection) -> Self {
        let workspace = tempfile::tempdir().unwrap();
        let storage = workspace.path().join("storage");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let schema = format!("mmmpm_test_{}_publish_{test}", std::process::id());
        let (sender, receiver) = mpsc::channel();
        let registry_url = url.clone();
        let protection = protection(&url);
        let thread = thread::spawn(move || {
            actix_web::rt::System::new().block_on(async move {
                let database = std::env::var("MMMPM_TEST_DATABASE_URL").unwrap_or_else(|_| {
                    "postgres://mmmpm:mmmpm_dev_password@localhost:5432/mmmpm_registry".to_string()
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
                    Registry::new(db.clone(), registry_url, storage)
                        .with_limits(LIMITS)
                        .with_protection(protection),
                );
                let server = HttpServer::new(move || {
                    let verify = web::post().to(|| async { r#"{"success":true}"# });
                    App::new()
                        .app_data(registry.clone())
                        .configure(configure)
                        .route("/verify", verify)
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

    pub fn root(&self) -> &Path {
        self.workspace.path()
    }

    /// Run mmmpm in a package with the key of `author`.
    pub fn mmmpm(&self, author: &str, directory: &str, args: &[&str]) -> Output {
        let key = self.root().join("keys").join(author);
        let cache = self.root().join("cache");
        let envs = [
            ("MMMPM_KEY_FILE", key.to_str().unwrap()),
            ("MMMPM_KEY_PASSPHRASE", "correct horse"),
            ("MMMPM_REGISTRY", &self.url),
            ("MMMPM_CACHE_DIR", cache.to_str().unwrap()),
        ];
        mmmpm(&self.root().join(directory), args, &envs)
    }

    pub fn succeed(&self, author: &str, directory: &str, args: &[&str]) {
        let output = self.mmmpm(author, directory, args);
        assert!(output.status.success(), "{output:?}");
    }

    pub fn get(&self, path: &str) -> Vec<u8> {
        let url = format!("{}/v1/{path}", self.url);
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let response = reqwest::get(url).await.unwrap();
            assert!(response.status().is_success(), "{path}");
            response.bytes().await.unwrap().to_vec()
        })
    }

    pub fn status(&self, path: &str) -> u16 {
        let url = format!("{}/v1/{path}", self.url);
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(async { reqwest::get(url).await.unwrap().status().as_u16() })
    }

    pub fn json<T: DeserializeOwned>(&self, path: &str) -> T {
        serde_json::from_slice(&self.get(path)).unwrap()
    }
}

impl TestRegistry {
    /// Stop answering requests.
    pub fn stop(&mut self) {
        if let Some(handle) = self.stop.take() {
            // The command is sent right away. The future only waits for the end.
            drop(handle.stop(false));
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for TestRegistry {
    fn drop(&mut self) {
        self.stop();
    }
}
