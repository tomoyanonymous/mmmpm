//! Tests of the HTTP interface with a real database
//!
//! They need PostgreSQL. `MMMPM_TEST_DATABASE_URL` replaces the database of `docker/compose.yml`.
//! Every test creates a schema of its own, so the other tables of the database stay unchanged.

use actix_web::http::{header, Method, StatusCode};
use actix_web::{test, web, App};
use ed25519_dalek::SigningKey;
use migration::{Migrator, MigratorTrait};
use mmmpm_common::api::{ApiError, KeyStatus, Published, Work};
use mmmpm_common::confirmation::ConfirmationRequest;
use mmmpm_common::crypto::{Digest, PublicKey};
use mmmpm_common::dsse::{Envelope, Payload};
use mmmpm_common::name_record::{NameHistory, NameRecord, NameRecordVersion};
use mmmpm_common::release::{
    Artifact, ArtifactKind, Release, ReleaseDependency, ReleaseMetadata, ReleaseVersion,
    VerifiedRelease,
};
use mmmpm_common::yank::{Yank, YankVersion};
use mmmpm_server::{configure, Limits, Policy, Protection, Registry, Storage, Turnstile};
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DbBackend, DbConn, Statement};
use serde::de::DeserializeOwned;

const REGISTRY: &str = "https://registry.example.com";
const TIME: &str = "2026-12-28T00:00:00Z";
const RECORD: &str = "/v1/publish/name-record";
const RELEASE: &str = "/v1/publish/release";
const YANK: &str = "/v1/publish/yank";
/// Content of the package archive in all releases
const ARCHIVE: &[u8] = b"archive";
const LIMITS: Limits = Limits {
    package: 1_000,
    release: 3_000_000,
};

/// Registry in a new schema, which is removed by [`TestRegistry::remove`]
struct TestRegistry {
    db: DbConn,
    schema: String,
    registry: web::Data<Registry>,
    directory: tempfile::TempDir,
}

impl TestRegistry {
    async fn new(test: &str) -> Self {
        let url = std::env::var("MMMPM_TEST_DATABASE_URL").unwrap_or_else(|_| {
            "postgres://mmmpm:mmmpm_dev_password@localhost:5432/mmmpm_registry".to_string()
        });
        let schema = format!("mmmpm_test_{}_{test}", std::process::id());
        let mut options = ConnectOptions::new(url);
        options
            .set_schema_search_path(schema.clone())
            .max_connections(4);
        let db = Database::connect(options).await.unwrap();
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        Migrator::up(&db, None).await.unwrap();
        let directory = tempfile::tempdir().unwrap();
        let storage = Storage::open(directory.path().to_str().unwrap(), []).unwrap();
        let registry = Registry::new(db.clone(), REGISTRY, storage).with_limits(LIMITS);
        Self {
            registry: web::Data::new(registry),
            db,
            schema,
            directory,
        }
    }

    /// The same registry with other settings against misuse
    fn protected(self, protection: Protection) -> Self {
        let registry = self.registry.get_ref().clone().with_protection(protection);
        Self {
            registry: web::Data::new(registry),
            ..self
        }
    }

    async fn request(&self, request: test::TestRequest) -> (StatusCode, web::Bytes) {
        let app = test::init_service(
            App::new()
                .app_data(self.registry.clone())
                .configure(configure),
        )
        .await;
        let response = test::call_service(&app, request.to_request()).await;
        (response.status(), test::read_body(response).await)
    }

    async fn post(&self, path: &str, envelope: &Envelope) -> (StatusCode, web::Bytes) {
        if path == RELEASE {
            let archive = Digest::of(ARCHIVE).to_string();
            self.upload(envelope, &[(&archive, ARCHIVE)]).await
        } else {
            let request = test::TestRequest::post().uri(path).set_json(envelope);
            self.request(request).await
        }
    }

    async fn upload(
        &self,
        envelope: &Envelope,
        files: &[(&str, &[u8])],
    ) -> (StatusCode, web::Bytes) {
        let envelope = serde_json::to_vec(envelope).unwrap();
        let parts: Vec<(&str, &[u8])> = [("envelope", envelope.as_slice())]
            .into_iter()
            .chain(files.iter().copied())
            .collect();
        self.request(multipart(&parts)).await
    }

    /// Number of files in the storage
    fn stored_files(&self) -> usize {
        std::fs::read_dir(self.directory.path().join("sha256")).map_or(0, Iterator::count)
    }

    async fn publish(&self, path: &str, envelope: &Envelope) -> Digest {
        let (status, body) = self.post(path, envelope).await;
        assert_eq!(status, StatusCode::CREATED, "{body:?}");
        serde_json::from_slice::<Published>(&body).unwrap().digest
    }

    async fn refuse(&self, path: &str, envelope: &Envelope) -> (u16, String) {
        error(self.post(path, envelope).await)
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> T {
        let (status, body) = self.request(test::TestRequest::get().uri(path)).await;
        assert_eq!(status, StatusCode::OK, "{body:?}");
        serde_json::from_slice(&body).unwrap()
    }

    async fn remove(self) {
        self.db
            .execute_unprepared(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .await
            .unwrap();
    }
}

fn multipart(parts: &[(&str, &[u8])]) -> test::TestRequest {
    let body = parts
        .iter()
        .flat_map(|(name, content)| {
            let head =
                format!("--limit\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n");
            [head.as_bytes(), content, b"\r\n"].concat()
        })
        .chain(*b"--limit--\r\n")
        .collect::<Vec<u8>>();
    test::TestRequest::post()
        .uri(RELEASE)
        .insert_header((header::CONTENT_TYPE, "multipart/form-data; boundary=limit"))
        .set_payload(body)
}

fn error((status, body): (StatusCode, web::Bytes)) -> (u16, String) {
    let error: ApiError = serde_json::from_slice(&body).unwrap();
    (status.as_u16(), error.code)
}

fn refusal(status: u16, code: &str) -> (u16, String) {
    (status, code.to_string())
}

fn key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

fn sign<P: Payload>(payload: &P, signers: &[u8]) -> Envelope {
    let keys: Vec<SigningKey> = signers.iter().map(|seed| key(*seed)).collect();
    Envelope::sign(payload, &keys.iter().collect::<Vec<_>>()).unwrap()
}

fn record(name: &str, seed: u8, previous: Option<Digest>) -> NameRecord {
    NameRecord {
        schema_version: NameRecordVersion::V1,
        registry: REGISTRY.to_string(),
        name: name.to_string(),
        keys: vec![PublicKey::from(&key(seed))],
        previous,
        reset: false,
        created_at: TIME.to_string(),
    }
}

fn release(name: &str, name_record: Digest, version: &str) -> Release {
    Release {
        schema_version: ReleaseVersion::V1,
        name: name.to_string(),
        name_record,
        version: version.parse().unwrap(),
        created_at: TIME.to_string(),
        mimium_req: None,
        dependencies: vec![],
        artifacts: vec![Artifact {
            kind: ArtifactKind::Package,
            digest: Digest::of(ARCHIVE),
            size: ARCHIVE.len() as u64,
            media_type: "application/gzip".to_string(),
            path: None,
            target: None,
            abi: None,
        }],
        metadata: ReleaseMetadata {
            title: None,
            author: "音楽家".to_string(),
            license: "MIT".to_string(),
            url: None,
        },
    }
}

fn versions(work: &Work) -> Vec<String> {
    work.releases
        .iter()
        .map(|release| release.version.to_string())
        .collect()
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn published_data_can_be_verified_by_a_client() {
    let server = TestRegistry::new("round_trip").await;
    let name_record = sign(&record("my-synth", 1, None), &[1]);
    let owner = server.publish(RECORD, &name_record).await;
    // Sorted as text, 1.10.0 would come before 1.9.0.
    let newer = sign(&release("my-synth", owner, "1.10.0"), &[1]);
    let older = sign(&release("my-synth", owner, "1.9.0"), &[1]);
    let digest = server.publish(RELEASE, &newer).await;
    server.publish(RELEASE, &older).await;

    let work: Work = server.get("/v1/works/my-synth").await;
    assert_eq!(work.owner, owner);
    assert_eq!(versions(&work), ["1.9.0", "1.10.0"]);
    assert_eq!(work.releases[1].digest, digest);

    let records: Vec<Envelope> = server.get("/v1/works/my-synth/records").await;
    assert_eq!(records, [name_record]);
    let history = NameHistory::verify(REGISTRY, "my-synth", &records).unwrap();
    let envelope: Envelope = server.get(&format!("/v1/releases/{digest}")).await;
    assert_eq!(envelope, newer);
    let verified = VerifiedRelease::verify(&envelope, &history).unwrap();
    assert_eq!(verified.digest(), digest);
    server.remove().await;
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn publishing_again_changes_nothing() {
    let server = TestRegistry::new("again").await;
    let first = sign(&record("my-synth", 1, None), &[1]);
    let owner = server.publish(RECORD, &first).await;
    let old_release = sign(&release("my-synth", owner, "1.0.0"), &[1]);
    server.publish(RELEASE, &old_release).await;
    let second = sign(&record("my-synth", 2, Some(owner)), &[1, 2]);
    server.publish(RECORD, &second).await;

    // The answer may have been lost, so this also works after a rotation.
    for (path, envelope) in [(RECORD, &first), (RECORD, &second), (RELEASE, &old_release)] {
        let (status, body) = server.post(path, envelope).await;
        assert_eq!(status, StatusCode::OK, "{body:?}");
    }
    let records: Vec<Envelope> = server.get("/v1/works/my-synth/records").await;
    assert_eq!(records, [first, second]);
    let work: Work = server.get("/v1/works/my-synth").await;
    assert_eq!(versions(&work), ["1.0.0"]);
    server.remove().await;
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn name_belongs_to_its_first_author() {
    let server = TestRegistry::new("first_author").await;
    let owner = server
        .publish(RECORD, &sign(&record("my-synth", 1, None), &[1]))
        .await;

    for name in ["my-synth", "my_synth"] {
        let claim = sign(&record(name, 2, None), &[2]);
        assert_eq!(
            server.refuse(RECORD, &claim).await,
            refusal(409, "name_taken")
        );
    }

    // Neither a rotation nor a release by someone else is accepted.
    let rotation = sign(&record("my-synth", 2, Some(owner)), &[2]);
    assert_eq!(
        server.refuse(RECORD, &rotation).await,
        refusal(422, "invalid_name_record")
    );
    let foreign = sign(&release("my-synth", owner, "1.0.0"), &[2]);
    assert_eq!(
        server.refuse(RELEASE, &foreign).await,
        refusal(422, "invalid_release")
    );
    server.remove().await;
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn only_one_of_two_simultaneous_authors_gets_a_name() {
    let server = TestRegistry::new("race").await;
    let [first, second] = [("my-synth", 1), ("my_synth", 2)]
        .map(|(name, seed)| sign(&record(name, seed, None), &[seed]));
    let (first, second) = tokio::join!(server.post(RECORD, &first), server.post(RECORD, &second));
    let (accepted, refused): (Vec<_>, Vec<_>) = [first, second]
        .into_iter()
        .partition(|(status, _)| *status == StatusCode::CREATED);
    assert_eq!(accepted.len(), 1);
    let refused = refused.into_iter().map(error).collect::<Vec<_>>();
    assert_eq!(refused, [refusal(409, "name_taken")]);
    server.remove().await;
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn owner_is_never_reset_by_a_request() {
    let server = TestRegistry::new("reset").await;
    let owner = server
        .publish(RECORD, &sign(&record("my-synth", 1, None), &[1]))
        .await;
    let reset = NameRecord {
        reset: true,
        ..record("my-synth", 2, Some(owner))
    };
    assert_eq!(
        server.refuse(RECORD, &sign(&reset, &[2])).await,
        refusal(403, "reset_forbidden")
    );
    let work: Work = server.get("/v1/works/my-synth").await;
    assert_eq!(work.owner, owner);
    server.remove().await;
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn new_data_has_to_use_the_latest_record() {
    let server = TestRegistry::new("rotation").await;
    let first = server
        .publish(RECORD, &sign(&record("my-synth", 1, None), &[1]))
        .await;
    let second = server
        .publish(RECORD, &sign(&record("my-synth", 2, Some(first)), &[1, 2]))
        .await;

    let not_latest = refusal(409, "name_record_not_latest");
    // The old key could otherwise still publish, or take the name back.
    let old_owner = sign(&release("my-synth", first, "1.0.0"), &[1]);
    assert_eq!(server.refuse(RELEASE, &old_owner).await, not_latest);
    let fork = sign(&record("my-synth", 3, Some(first)), &[1, 3]);
    assert_eq!(server.refuse(RECORD, &fork).await, not_latest);
    server
        .publish(RELEASE, &sign(&release("my-synth", second, "1.0.0"), &[2]))
        .await;
    server
        .publish(RECORD, &sign(&record("my-synth", 3, Some(second)), &[2, 3]))
        .await;
    let records: Vec<Envelope> = server.get("/v1/works/my-synth/records").await;
    assert!(NameHistory::verify(REGISTRY, "my-synth", &records).is_ok());
    server.remove().await;
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn version_is_published_once() {
    let server = TestRegistry::new("version").await;
    let owner = server
        .publish(RECORD, &sign(&record("my-synth", 1, None), &[1]))
        .await;
    let publish = |version: &str| sign(&release("my-synth", owner, version), &[1]);
    server.publish(RELEASE, &publish("1.0.0+first")).await;
    assert_eq!(
        server.refuse(RELEASE, &publish("1.0.0+second")).await,
        refusal(409, "version_exists")
    );
    server.publish(RELEASE, &publish("1.0.0-beta")).await;
    // An index of PostgreSQL could not store it.
    assert_eq!(
        server
            .refuse(RELEASE, &publish(&format!("1.0.0-{}", "a".repeat(10_000))))
            .await,
        refusal(422, "invalid_release")
    );
    server.remove().await;
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn dependencies_have_to_be_registered() {
    let server = TestRegistry::new("dependencies").await;
    let owner = server
        .publish(RECORD, &sign(&record("my-synth", 1, None), &[1]))
        .await;
    let song = |dependencies: &[&str]| {
        let dependencies = dependencies
            .iter()
            .map(|name| ReleaseDependency {
                name: name.to_string(),
                version_req: "^1.0".parse().unwrap(),
            })
            .collect();
        let release = Release {
            dependencies,
            ..release("my-synth", owner, "1.0.0")
        };
        sign(&release, &[1])
    };
    let unknown = refusal(422, "unknown_dependency");
    assert_eq!(server.refuse(RELEASE, &song(&["my-reverb"])).await, unknown);
    // Another spelling is another name for the client.
    let other = server
        .publish(RECORD, &sign(&record("my_reverb", 2, None), &[2]))
        .await;
    assert_ne!(other, owner);
    assert_eq!(server.refuse(RELEASE, &song(&["my-reverb"])).await, unknown);
    server.publish(RELEASE, &song(&["my_reverb"])).await;
    server.remove().await;
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn refused_claim_leaves_the_name_free() {
    let server = TestRegistry::new("refused").await;
    let invalid = [
        (
            sign(&record("my-synth", 1, None), &[2]),
            "invalid_name_record",
        ),
        (
            sign(
                &NameRecord {
                    registry: "https://other.example.com".to_string(),
                    ..record("my-synth", 1, None)
                },
                &[1],
            ),
            "invalid_name_record",
        ),
        (
            sign(
                &NameRecord {
                    created_at: "yesterday".to_string(),
                    ..record("my-synth", 1, None)
                },
                &[1],
            ),
            "invalid_time",
        ),
        (sign(&record("filter", 1, None), &[1]), "invalid_name"),
        (
            sign(&record(&"a".repeat(10_000), 1, None), &[1]),
            "invalid_name",
        ),
        (
            sign(&release("my-synth", Digest::of(b""), "1.0.0"), &[1]),
            "invalid_envelope",
        ),
    ];
    for (envelope, code) in &invalid {
        assert_eq!(server.refuse(RECORD, envelope).await, refusal(422, code));
    }
    let missing = test::TestRequest::get().uri("/v1/works/my-synth");
    assert_eq!(
        error(server.request(missing).await),
        refusal(404, "unknown_name")
    );
    server
        .publish(RECORD, &sign(&record("my-synth", 3, None), &[3]))
        .await;
    let unregistered = sign(&release("other", Digest::of(b""), "1.0.0"), &[1]);
    assert_eq!(
        server.refuse(RELEASE, &unregistered).await,
        refusal(404, "unknown_name")
    );
    server.remove().await;
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn files_can_be_downloaded() {
    let server = TestRegistry::new("download").await;
    let owner = server
        .publish(RECORD, &sign(&record("my-synth", 1, None), &[1]))
        .await;
    let recording: Vec<u8> = (0..2_000_000_u32).map(|i| (i % 251) as u8).collect();
    let asset = Digest::of(&recording);
    let with_asset = Release {
        artifacts: release("my-synth", owner, "1.0.0")
            .artifacts
            .into_iter()
            .chain([Artifact {
                kind: ArtifactKind::Asset,
                digest: asset,
                size: recording.len() as u64,
                media_type: "audio/wav".to_string(),
                path: Some("rain.wav".to_string()),
                target: None,
                abi: None,
            }])
            .collect(),
        ..release("my-synth", owner, "1.0.0")
    };
    let envelope = sign(&with_asset, &[1]);
    let archive = Digest::of(ARCHIVE);
    // The order of the files does not matter.
    let files: [(&str, &[u8]); 2] = [
        (&asset.to_string(), &recording),
        (&archive.to_string(), ARCHIVE),
    ];
    let (status, body) = server.upload(&envelope, &files).await;
    assert_eq!(status, StatusCode::CREATED, "{body:?}");
    // The next version shares a file with the first one.
    server
        .publish(RELEASE, &sign(&release("my-synth", owner, "1.0.1"), &[1]))
        .await;
    assert_eq!(server.stored_files(), 2);

    for (digest, content) in [(archive, ARCHIVE), (asset, &recording[..])] {
        let request = test::TestRequest::with_uri(&format!("/v1/blobs/{digest}"));
        let (status, body) = server.request(request).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body == content);
    }
    server.remove().await;
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn release_needs_exactly_its_files() {
    let server = TestRegistry::new("files").await;
    let owner = server
        .publish(RECORD, &sign(&record("my-synth", 1, None), &[1]))
        .await;
    let envelope = sign(&release("my-synth", owner, "1.0.0"), &[1]);
    let archive = Digest::of(ARCHIVE).to_string();
    let other = Digest::of(b"other").to_string();
    let refused: [&[(&str, &[u8])]; 6] = [
        &[],
        &[(&archive, b"changed")],
        &[(&archive, b"arch")],
        &[(&archive, b"archive and more")],
        &[(&archive, ARCHIVE), (&other, b"other")],
        &[(&archive, ARCHIVE), (&archive, ARCHIVE)],
    ];
    for files in refused {
        assert_eq!(
            error(server.upload(&envelope, files).await),
            refusal(422, "invalid_artifacts")
        );
    }
    // Someone who does not own the name cannot store files.
    let foreign = sign(&release("my-synth", owner, "1.0.0"), &[2]);
    assert_eq!(
        server.refuse(RELEASE, &foreign).await,
        refusal(422, "invalid_release")
    );
    assert_eq!(server.stored_files(), 0);
    let work: Work = server.get("/v1/works/my-synth").await;
    assert!(work.releases.is_empty());
    server.publish(RELEASE, &envelope).await;
    server.remove().await;
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn signed_sizes_are_limited() {
    let server = TestRegistry::new("sizes").await;
    assert_eq!(server.get::<Limits>("/v1/limits").await, LIMITS);
    let owner = server
        .publish(RECORD, &sign(&record("my-synth", 1, None), &[1]))
        .await;
    let valid = release("my-synth", owner, "1.0.0");
    let archive = valid.artifacts[0].clone();
    let large_archive = Artifact {
        size: LIMITS.package + 1,
        ..archive.clone()
    };
    let large_asset = Artifact {
        kind: ArtifactKind::Asset,
        digest: Digest::of(b"asset"),
        path: Some("asset".to_string()),
        size: u64::MAX,
        ..archive.clone()
    };
    for artifacts in [vec![large_archive], vec![archive, large_asset]] {
        let release = Release {
            artifacts,
            ..valid.clone()
        };
        assert_eq!(
            server.refuse(RELEASE, &sign(&release, &[1])).await,
            refusal(413, "too_large")
        );
    }
    server.remove().await;
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn malformed_requests_get_a_json_error() {
    let server = TestRegistry::new("malformed").await;
    let json = (header::CONTENT_TYPE, "application/json");
    let mut null_in_hint = sign(&record("my-synth", 1, None), &[1]);
    null_in_hint.signatures[0].keyid = "\0".to_string();
    let requests = [
        (
            test::TestRequest::with_uri(RECORD)
                .method(Method::POST)
                .insert_header(json)
                .set_payload("{"),
            refusal(400, "invalid_request"),
        ),
        (
            test::TestRequest::with_uri(RECORD)
                .method(Method::POST)
                .set_json(null_in_hint),
            refusal(400, "invalid_request"),
        ),
        (
            test::TestRequest::with_uri("/v1/works/my%00synth"),
            refusal(422, "invalid_name"),
        ),
        (
            test::TestRequest::with_uri("/v1/releases/1.0.0"),
            refusal(400, "invalid_request"),
        ),
        (
            test::TestRequest::with_uri(&format!("/v1/releases/{}", Digest::of(b""))),
            refusal(404, "unknown_release"),
        ),
        (
            multipart(&[("envelope", b"{")]),
            refusal(400, "invalid_request"),
        ),
        (
            multipart(&[("envelope", &vec![b' '; 300_000])]),
            refusal(400, "invalid_request"),
        ),
        (
            multipart(&[("archive", ARCHIVE)]),
            refusal(400, "invalid_request"),
        ),
        (
            test::TestRequest::with_uri(&format!("/v1/blobs/{}", Digest::of(b""))),
            refusal(404, "unknown_file"),
        ),
    ];
    for (request, expected) in requests {
        assert_eq!(error(server.request(request).await), expected);
    }
    server.remove().await;
}

fn yank(name_record: Digest, release: Digest, yanked: bool, previous: Option<Digest>) -> Yank {
    Yank {
        schema_version: YankVersion::V1,
        name: "my-synth".to_string(),
        name_record,
        release,
        yanked,
        previous,
        created_at: TIME.to_string(),
    }
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn owner_can_yank_and_allow_a_release() {
    let server = TestRegistry::new("yank").await;
    let owner = server
        .publish(RECORD, &sign(&record("my-synth", 1, None), &[1]))
        .await;
    let digest = server
        .publish(RELEASE, &sign(&release("my-synth", owner, "1.0.0"), &[1]))
        .await;
    let state = || async {
        let work: Work = server.get("/v1/works/my-synth").await;
        (work.releases[0].yanked, work.releases[0].last_yank)
    };
    assert_eq!(state().await, (false, None));

    let first = sign(&yank(owner, digest, true, None), &[1]);
    let foreign = sign(&yank(owner, digest, true, None), &[2]);
    assert_eq!(
        server.refuse(YANK, &foreign).await,
        refusal(422, "invalid_yank")
    );
    let yanked = server.publish(YANK, &first).await;
    assert_eq!(state().await, (true, Some(yanked)));
    // The release itself stays available for projects that locked it.
    let _: Envelope = server.get(&format!("/v1/releases/{digest}")).await;

    let undone = server
        .publish(YANK, &sign(&yank(owner, digest, false, Some(yanked)), &[1]))
        .await;
    // An old statement does not yank the release again.
    assert_eq!(server.post(YANK, &first).await.0, StatusCode::OK);
    assert_eq!(state().await, (false, Some(undone)));
    let stale = sign(&yank(owner, digest, true, Some(yanked)), &[1]);
    assert_eq!(
        server.refuse(YANK, &stale).await,
        refusal(409, "yank_not_latest")
    );

    // After a rotation, the old key cannot yank any more.
    let rotated = server
        .publish(RECORD, &sign(&record("my-synth", 2, Some(owner)), &[1, 2]))
        .await;
    let old_key = sign(&yank(owner, digest, true, Some(undone)), &[1]);
    assert_eq!(
        server.refuse(YANK, &old_key).await,
        refusal(409, "name_record_not_latest")
    );
    let old_key = sign(&yank(rotated, digest, true, Some(undone)), &[1]);
    assert_eq!(
        server.refuse(YANK, &old_key).await,
        refusal(422, "invalid_yank")
    );
    let unknown = sign(&yank(rotated, Digest::of(b""), true, None), &[2]);
    assert_eq!(
        server.refuse(YANK, &unknown).await,
        refusal(404, "unknown_release")
    );
    server.remove().await;
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn operator_removes_releases_and_only_unused_files() {
    let server = TestRegistry::new("remove").await;
    let owner = server
        .publish(RECORD, &sign(&record("my-synth", 1, None), &[1]))
        .await;
    let extra = b"extra";
    let bad = Release {
        artifacts: vec![
            release("my-synth", owner, "1.0.0").artifacts[0].clone(),
            Artifact {
                kind: ArtifactKind::Asset,
                digest: Digest::of(extra),
                size: extra.len() as u64,
                media_type: "audio/wav".to_string(),
                path: Some("extra.wav".to_string()),
                target: None,
                abi: None,
            },
        ],
        ..release("my-synth", owner, "1.0.0")
    };
    let bad = sign(&bad, &[1]);
    let (archive, asset) = (
        Digest::of(ARCHIVE).to_string(),
        Digest::of(extra).to_string(),
    );
    let files = [
        (archive.as_str(), ARCHIVE),
        (asset.as_str(), extra.as_slice()),
    ];
    let (status, body) = server.upload(&bad, &files).await;
    assert_eq!(status, StatusCode::CREATED, "{body:?}");
    let digest = serde_json::from_slice::<Published>(&body).unwrap().digest;
    let good = sign(&release("my-synth", owner, "1.1.0"), &[1]);
    server.publish(RELEASE, &good).await;
    assert_eq!(server.stored_files(), 2);

    // Removed with its own file, but not with the one that the other release has too
    let version = "1.0.0".parse().unwrap();
    let removal = server
        .registry
        .remove("my-synth", Some(&version), "malware")
        .await
        .unwrap();
    assert_eq!(
        (removal.releases, removal.deleted, removal.missing),
        (1, 1, 0)
    );
    assert_eq!(removal.sharing, ["my-synth 1.1.0"]);
    assert_eq!(server.stored_files(), 1);
    let work: Work = server.get("/v1/works/my-synth").await;
    assert_eq!(versions(&work), ["1.1.0"]);
    let request = test::TestRequest::get().uri(&format!("/v1/releases/{digest}"));
    let (status, body) = server.request(request).await;
    let answer: ApiError = serde_json::from_slice(&body).unwrap();
    assert_eq!(status, StatusCode::GONE);
    assert!(answer.message.contains("malware"), "{}", answer.message);

    // Neither the same release nor the same version comes back.
    let (status, body) = server.upload(&bad, &files).await;
    assert_eq!(error((status, body)), refusal(410, "release_removed"));
    let again = sign(&release("my-synth", owner, "1.0.0"), &[1]);
    assert_eq!(
        server.refuse(RELEASE, &again).await,
        refusal(409, "version_exists")
    );
    // Repeating the command changes nothing.
    let removal = server
        .registry
        .remove("my-synth", Some(&version), "malware")
        .await
        .unwrap();
    assert_eq!(
        (removal.releases, removal.deleted, removal.missing),
        (0, 0, 0)
    );
    let unknown = "3.0.0".parse().unwrap();
    assert!(server
        .registry
        .remove("my-synth", Some(&unknown), "malware")
        .await
        .is_err());

    // Without a version, the name is blocked as well.
    let removal = server
        .registry
        .remove("my-synth", None, "spam")
        .await
        .unwrap();
    assert_eq!((removal.releases, removal.deleted), (1, 1));
    assert_eq!(server.stored_files(), 0);
    let next = sign(&release("my-synth", owner, "2.0.0"), &[1]);
    let rotation = sign(&record("my-synth", 2, Some(owner)), &[1, 2]);
    for (path, envelope) in [(RELEASE, &next), (RECORD, &rotation)] {
        assert_eq!(
            server.refuse(path, envelope).await,
            refusal(403, "name_blocked")
        );
    }
    let statement = sign(&yank(owner, digest, false, None), &[1]);
    assert_eq!(
        server.refuse(YANK, &statement).await,
        refusal(403, "name_blocked")
    );
    server.registry.block("my-synth", None).await.unwrap();
    server.publish(RELEASE, &next).await;
    assert_eq!(server.stored_files(), 1);
    server.remove().await;
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn operator_gives_a_name_to_a_new_owner() {
    let server = TestRegistry::new("new_owner").await;
    let first = sign(&record("my-synth", 1, None), &[1]);
    let owner = server.publish(RECORD, &first).await;
    let reset = |previous, signer| {
        let record = NameRecord {
            reset: true,
            ..record("my-synth", 2, Some(previous))
        };
        sign(&record, &[signer])
    };
    // The new owner has to have the key, and nobody can use a request for an earlier state.
    let without_time = NameRecord {
        reset: true,
        created_at: "yesterday".to_string(),
        ..record("my-synth", 2, Some(owner))
    };
    for request in [
        sign(&without_time, &[2]),
        reset(owner, 1),
        reset(Digest::of(b""), 2),
        sign(&record("my-synth", 2, Some(owner)), &[1, 2]),
    ] {
        assert!(server.registry.reset_owner(&request).await.is_err());
    }
    let request = reset(owner, 2);
    let change = server.registry.check_reset(&request).await.unwrap();
    assert_eq!(change.old_keys, [PublicKey::from(&key(1))]);
    assert_eq!(change.new_keys, [PublicKey::from(&key(2))]);
    let work: Work = server.get("/v1/works/my-synth").await;
    assert_eq!(work.owner, owner);

    server.registry.reset_owner(&request).await.unwrap();
    let records: Vec<Envelope> = server.get("/v1/works/my-synth/records").await;
    let history = NameHistory::verify(REGISTRY, "my-synth", &records).unwrap();
    assert!(history.check_owner(&owner).is_err());
    let new_owner = history.owner();
    server
        .publish(
            RELEASE,
            &sign(&release("my-synth", new_owner, "1.0.0"), &[2]),
        )
        .await;
    server.remove().await;
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn files_can_be_deleted_after_selecting_the_right_storage() {
    let server = TestRegistry::new("storage").await;
    let owner = server
        .publish(RECORD, &sign(&record("my-synth", 1, None), &[1]))
        .await;
    server
        .publish(RELEASE, &sign(&release("my-synth", owner, "1.0.0"), &[1]))
        .await;
    let empty = tempfile::tempdir().unwrap();
    let storage = Storage::open(empty.path().to_str().unwrap(), []).unwrap();
    let elsewhere = Registry::new(server.db.clone(), REGISTRY, storage);
    let version = "1.0.0".parse().unwrap();
    let removal = elsewhere
        .remove("my-synth", Some(&version), "malware")
        .await
        .unwrap();
    assert_eq!(
        (removal.releases, removal.deleted, removal.missing),
        (1, 0, 1)
    );
    assert_eq!(server.stored_files(), 1);
    let removal = server
        .registry
        .remove("my-synth", Some(&version), "malware")
        .await
        .unwrap();
    assert_eq!(
        (removal.releases, removal.deleted, removal.missing),
        (0, 1, 0)
    );
    assert_eq!(server.stored_files(), 0);
    server.remove().await;
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn removal_wins_against_simultaneous_requests() {
    let server = TestRegistry::new("simultaneous").await;
    let owner = server
        .publish(RECORD, &sign(&record("my-synth", 1, None), &[1]))
        .await;
    let digest = server
        .publish(RELEASE, &sign(&release("my-synth", owner, "1.0.0"), &[1]))
        .await;
    let next = sign(&release("my-synth", owner, "2.0.0"), &[1]);
    let statement = sign(&yank(owner, digest, true, None), &[1]);
    // Whatever comes first, nothing is visible at the end, and no file is left.
    let (removal, _, _) = tokio::join!(
        server.registry.remove("my-synth", None, "spam"),
        server.post(RELEASE, &next),
        server.post(YANK, &statement),
    );
    removal.unwrap();
    let work: Work = server.get("/v1/works/my-synth").await;
    assert_eq!(versions(&work), [""; 0]);
    assert_eq!(server.stored_files(), 0);
    server.remove().await;
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn migration_finds_the_files_of_earlier_releases() {
    let server = TestRegistry::new("migration").await;
    let owner = server
        .publish(RECORD, &sign(&record("my-synth", 1, None), &[1]))
        .await;
    // PostgreSQL cannot read this title as JSON.
    let mut earlier = release("my-synth", owner, "1.0.0");
    earlier.metadata.title = Some("a\0b".to_string());
    server.publish(RELEASE, &sign(&earlier, &[1])).await;
    Migrator::down(&server.db, Some(1)).await.unwrap();
    Migrator::up(&server.db, None).await.unwrap();
    let removal = server
        .registry
        .remove("my-synth", None, "spam")
        .await
        .unwrap();
    assert_eq!((removal.releases, removal.deleted), (1, 1));
    server.remove().await;
}

/// Fields that `mmmpm publish` puts into the address of the page for a confirmation
fn link(seed: u8, policy: Option<&str>) -> [(&'static str, String); 2] {
    let key = key(seed);
    let public = PublicKey::from(&key);
    let policy = policy.map(|text| Digest::of(text.as_bytes()));
    let signature = ConfirmationRequest::new(REGISTRY, public, policy)
        .sign(&key)
        .unwrap();
    [("key", public.to_string()), ("signature", signature)]
}

fn confirmation(
    link: [(&'static str, String); 2],
    others: &[(&'static str, &str)],
) -> test::TestRequest {
    let others = others
        .iter()
        .map(|(name, value)| (*name, value.to_string()));
    let form: Vec<_> = link.into_iter().chain(others).collect();
    test::TestRequest::post().uri("/confirm").set_form(form)
}

/// Answers like Turnstile: only the token `person` is right, and only for the expected action.
async fn check_token(question: web::Json<serde_json::Value>) -> web::Json<serde_json::Value> {
    if question["secret"] != "secret" {
        return web::Json(
            serde_json::json!({ "success": false, "error-codes": ["invalid-input-secret"] }),
        );
    }
    let action = if question["response"] == "other-page" {
        "login"
    } else {
        "confirm-key"
    };
    let success = question["response"] != "bot";
    web::Json(serde_json::json!({ "success": success, "action": action, "error-codes": [] }))
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn new_key_is_confirmed_by_a_person_once() {
    let checker = actix_web::HttpServer::new(|| App::new().default_service(web::to(check_token)))
        .workers(1)
        .bind("127.0.0.1:0")
        .unwrap();
    let url = format!("http://{}/", checker.addrs()[0]);
    let checker = checker.run();
    let handle = checker.handle();
    actix_web::rt::spawn(checker);
    let turnstile = Turnstile::new("site\"key", "secret")
        .unwrap()
        .with_verify_url(url.clone());
    let wrong = Turnstile::new("site", "wrong")
        .unwrap()
        .with_verify_url(url);
    let server = TestRegistry::new("confirm").await;

    // Without Turnstile, the page works, but keys do not stay confirmed.
    let request = confirmation(link(1, None), &[]);
    assert_eq!(server.request(request).await.0, StatusCode::OK);
    let server = server.protected(Protection {
        turnstile: Some(wrong),
        ..Protection::default()
    });
    let token = [("cf-turnstile-response", "person")];
    let request = confirmation(link(1, None), &token);
    let (status, page) = server.request(request).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert!(page.starts_with(b"<!DOCTYPE html>"));

    let server = server.protected(Protection {
        turnstile: Some(turnstile.clone()),
        ..Protection::default()
    });

    let key = PublicKey::from(&key(1));
    let claim = sign(&record("my-synth", 1, None), &[1]);
    assert_eq!(
        server.refuse(RECORD, &claim).await,
        refusal(403, "key_not_confirmed")
    );
    let status = format!("/v1/keys/{key}");
    let confirmed = || async { server.get::<KeyStatus>(&status).await.confirmed };
    assert!(!confirmed().await);
    let page = test::TestRequest::get().uri(&format!(
        "/confirm?key={key}&signature={}",
        link(1, None)[1].1
    ));
    let (code, page) = server.request(page).await;
    let page = String::from_utf8(page.to_vec()).unwrap();
    assert_eq!(code, StatusCode::OK);
    assert!(
        page.contains(&format!("name=\"key\" value=\"{key}\"")),
        "{page}"
    );
    assert!(page.contains("data-sitekey=\"site&quot;key\""), "{page}");
    let injected = test::TestRequest::get().uri("/confirm?key=%22%3E%3Cscript%3E");
    let (code, answer) = server.request(injected).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(!String::from_utf8_lossy(&answer).contains("<script>"));

    let answer = |token: &str| confirmation(link(1, None), &[("cf-turnstile-response", token)]);
    // Only the owner of the key can create the address.
    let foreign = [link(1, None)[0].clone(), link(2, None)[1].clone()];
    let request = confirmation(foreign, &token);
    assert_eq!(server.request(request).await.0, StatusCode::FORBIDDEN);
    for token in ["", "bot", "other-page"] {
        assert_eq!(
            server.request(answer(token)).await.0,
            StatusCode::FORBIDDEN,
            "{token}"
        );
    }
    assert!(!confirmed().await);
    for _ in 0..2 {
        assert_eq!(server.request(answer("person")).await.0, StatusCode::OK);
    }
    assert!(confirmed().await);
    let owner = server.publish(RECORD, &claim).await;

    // With a policy, a failed check does not store the agreement either.
    let server = server.protected(Protection {
        turnstile: Some(turnstile.clone()),
        policy: Some(Policy::new("1", "Rules")),
        ..Protection::default()
    });
    let agree = |token| {
        let fields = [("agree", "yes"), ("cf-turnstile-response", token)];
        confirmation(link(3, Some("Rules")), &fields)
    };
    let third = format!("/v1/keys/{}", PublicKey::from(&self::key(3)));
    for (token, expected) in [("bot", false), ("person", true)] {
        server.request(agree(token)).await;
        let status: KeyStatus = server.get(&third).await;
        assert_eq!((status.confirmed, status.agreed), (expected, expected));
    }
    let server = server.protected(Protection {
        turnstile: Some(turnstile.clone()),
        ..Protection::default()
    });

    // The owner can use another key without a check, but that key cannot register names.
    server
        .publish(RECORD, &sign(&record("my-synth", 2, Some(owner)), &[1, 2]))
        .await;
    let other = sign(&record("other", 2, None), &[2]);
    assert_eq!(
        server.refuse(RECORD, &other).await,
        refusal(403, "key_not_confirmed")
    );
    server
        .registry
        .confirm_key(&PublicKey::from(&self::key(2)))
        .await
        .unwrap();
    server.publish(RECORD, &other).await;
    handle.stop(false).await;
    server.remove().await;
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn number_of_new_names_is_limited() {
    let server = TestRegistry::new("many_names").await;
    let claim = |i: usize, seed| sign(&record(&format!("synth-{i}"), seed, None), &[seed]);
    for i in 0..5 {
        server.publish(RECORD, &claim(i, 1)).await;
    }
    let limited = refusal(429, "rate_limited");
    assert_eq!(server.refuse(RECORD, &claim(5, 1)).await, limited);
    // Repeating a request is not a new name.
    assert_eq!(server.post(RECORD, &claim(0, 1)).await.0, StatusCode::OK);
    server.publish(RECORD, &claim(5, 2)).await;
    server.remove().await;
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn requests_are_counted_for_each_address() {
    let server = TestRegistry::new("addresses").await;
    let invalid = sign(&record("filter", 1, None), &[1]);
    let send = |server: &TestRegistry, forwarded: String| {
        let request = test::TestRequest::post()
            .uri(RECORD)
            .peer_addr("192.0.2.1:1234".parse().unwrap())
            .insert_header(("x-forwarded-for", forwarded))
            .set_json(&invalid);
        let registry = server.registry.clone();
        async move {
            let app = App::new().app_data(registry).configure(configure);
            let response =
                test::call_service(&test::init_service(app).await, request.to_request()).await;
            response.status().as_u16()
        }
    };
    // Requests recover with time, so a slow computer needs some more until the first refusal.
    let refused_after = async |server: &TestRegistry, forwarded: fn(usize) -> String| {
        for i in 0..200 {
            match send(server, forwarded(i)).await {
                422 => continue,
                429 => return Some(i),
                status => panic!("{status}"),
            }
        }
        None
    };
    // Without a proxy, nobody can pretend to have another address.
    let first = refused_after(&server, |i| format!("198.51.100.{i}")).await;
    assert!(first.is_some_and(|count| count >= 100), "{first:?}");
    // Requests that cannot be read count too.
    let unreadable = test::TestRequest::post()
        .uri(YANK)
        .peer_addr("192.0.2.1:1234".parse().unwrap())
        .set_payload("{");
    assert_eq!(
        server.request(unreadable).await.0,
        StatusCode::TOO_MANY_REQUESTS
    );

    let server = server.protected(Protection {
        trust_proxy: true,
        ..Protection::default()
    });
    // The last address is the one that the proxy saw.
    let first = refused_after(&server, |i| format!("198.51.100.{i}, 203.0.113.1:{i}")).await;
    assert!(first.is_some_and(|count| count >= 100), "{first:?}");
    assert_eq!(send(&server, "203.0.113.2".to_string()).await, 422);
    server.remove().await;
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn total_size_is_limited() {
    let size = ARCHIVE.len() as u64;
    let server = TestRegistry::new("total").await.protected(Protection {
        package_total: size,
        ..Protection::default()
    });
    let owner = server
        .publish(RECORD, &sign(&record("my-synth", 1, None), &[1]))
        .await;
    let with_asset = |version| {
        let mut release = release("my-synth", owner, version);
        release.artifacts.push(Artifact {
            kind: ArtifactKind::Asset,
            digest: Digest::of(b"rain"),
            size: 4,
            media_type: "audio/wav".to_string(),
            path: Some("rain.wav".to_string()),
            target: None,
            abi: None,
        });
        sign(&release, &[1])
    };
    // The same file counts once.
    for version in ["1.0.0", "1.0.1"] {
        server
            .publish(RELEASE, &sign(&release("my-synth", owner, version), &[1]))
            .await;
    }
    assert_eq!(
        server.refuse(RELEASE, &with_asset("1.1.0")).await,
        refusal(413, "package_full")
    );
    let server = server.protected(Protection {
        registry_total: size,
        ..Protection::default()
    });
    assert_eq!(
        server.refuse(RELEASE, &with_asset("1.1.0")).await,
        refusal(507, "registry_full")
    );
    server.remove().await;
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn pause_stops_only_new_data() {
    let server = TestRegistry::new("pause").await;
    let first = sign(&record("my-synth", 1, None), &[1]);
    let owner = server.publish(RECORD, &first).await;
    let old = sign(&release("my-synth", owner, "1.0.0"), &[1]);
    let digest = server.publish(RELEASE, &old).await;
    server.registry.pause("Spam").await.unwrap();
    server.registry.pause("Attack").await.unwrap();

    let paused = refusal(503, "paused");
    let claim = sign(&record("other", 1, None), &[1]);
    assert_eq!(server.refuse(RECORD, &claim).await, paused);
    let new = sign(&release("my-synth", owner, "1.1.0"), &[1]);
    let (status, body) = server.post(RELEASE, &new).await;
    assert!(String::from_utf8_lossy(&body).contains("Attack"));
    assert_eq!(error((status, body)), paused);
    // Installing, yanking, and replacing a stolen key are still possible.
    let _: Envelope = server.get(&format!("/v1/releases/{digest}")).await;
    server
        .publish(YANK, &sign(&yank(owner, digest, true, None), &[1]))
        .await;
    server
        .publish(RECORD, &sign(&record("my-synth", 2, Some(owner)), &[1, 2]))
        .await;

    server.registry.resume().await.unwrap();
    server.publish(RECORD, &claim).await;
    server.remove().await;
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn changes_of_keys_are_limited() {
    let server = TestRegistry::new("many_keys").await;
    let mut owner = server
        .publish(RECORD, &sign(&record("my-synth", 1, None), &[1]))
        .await;
    for i in 0..10 {
        let (old, new) = (1 + i % 2, 2 - i % 2);
        let next = sign(&record("my-synth", new, Some(owner)), &[old, new]);
        owner = server.publish(RECORD, &next).await;
    }
    let next = sign(&record("my-synth", 2, Some(owner)), &[1, 2]);
    assert_eq!(
        server.refuse(RECORD, &next).await,
        refusal(429, "rate_limited")
    );
    let mut large = sign(&record("other", 1, None), &[1]);
    let signature = large.signatures[0].clone();
    large.signatures.resize(200, signature);
    assert_eq!(
        server.refuse(RECORD, &large).await,
        refusal(400, "invalid_request")
    );
    server.remove().await;
}

/// A request without a valid signature is refused at once, also while a release is being stored.
#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn strangers_do_not_wait_for_the_lock() {
    use sea_orm::TransactionTrait;
    let server = TestRegistry::new("strangers").await;
    let owner = server
        .publish(RECORD, &sign(&record("my-synth", 1, None), &[1]))
        .await;
    let release = sign(&release("my-synth", owner, "1.0.0"), &[1]);
    let digest = server.publish(RELEASE, &release).await;
    let lock = server.db.begin().await.unwrap();
    lock.execute_unprepared("SELECT * FROM works FOR UPDATE")
        .await
        .unwrap();
    let limit = std::time::Duration::from_secs(5);
    let yank = sign(&yank(owner, digest, true, None), &[2]);
    let answer = actix_web::rt::time::timeout(limit, server.refuse(YANK, &yank)).await;
    assert_eq!(answer.unwrap(), refusal(422, "invalid_yank"));
    let next = sign(&record("my-synth", 2, Some(owner)), &[2]);
    let answer = actix_web::rt::time::timeout(limit, server.refuse(RECORD, &next)).await;
    assert_eq!(answer.unwrap(), refusal(422, "invalid_name_record"));
    lock.rollback().await.unwrap();
    server.remove().await;
}

#[actix_web::test]
#[ignore = "needs PostgreSQL"]
async fn authors_agree_to_the_policy() {
    let with = |server: TestRegistry, version: &str, text: &str| {
        server.protected(Protection {
            policy: Some(Policy::new(version, text)),
            ..Protection::default()
        })
    };
    let server = TestRegistry::new("policy").await;
    let missing = test::TestRequest::get().uri("/policy");
    assert_eq!(server.request(missing).await.0, StatusCode::NOT_FOUND);

    let text = "No <b>spam</b>";
    let server = with(server, "1", text);
    let page = test::TestRequest::get().uri("/policy");
    let (status, page) = server.request(page).await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&page).contains("No &lt;b>spam&lt;/b>"));

    let refused = refusal(403, "policy_not_agreed");
    let claim = sign(&record("my-synth", 1, None), &[1]);
    assert_eq!(server.refuse(RECORD, &claim).await, refused);
    let agree = async |server: &TestRegistry, seed: u8, policy: &str, checked: bool| {
        let fields = [("agree", "yes")];
        let fields = &fields[..usize::from(checked)];
        let request = confirmation(link(seed, Some(policy)), fields);
        server.request(request).await.0
    };
    // The checkbox is necessary, and the signature has to be for the current text.
    let forbidden = StatusCode::FORBIDDEN;
    assert_eq!(agree(&server, 1, text, false).await, forbidden);
    assert_eq!(agree(&server, 1, "Old text", true).await, forbidden);
    let foreign = [link(1, None)[0].clone(), link(2, Some(text))[1].clone()];
    let request = confirmation(foreign, &[("agree", "yes")]);
    assert_eq!(server.request(request).await.0, forbidden);
    assert_eq!(server.refuse(RECORD, &claim).await, refused);
    assert_eq!(agree(&server, 1, text, true).await, StatusCode::OK);
    // The registry can show later who agreed to which text.
    let stored = server
        .db
        .query_one(Statement::from_string(
            DbBackend::Postgres,
            "SELECT version, text, signature FROM agreements \
             JOIN policies ON policies.digest = agreements.policy",
        ))
        .await
        .unwrap()
        .unwrap();
    let column = |name: &str| stored.try_get::<String>("", name).unwrap();
    assert_eq!(column("version"), "1");
    assert_eq!(column("text"), text);
    assert_eq!(column("signature"), link(1, Some(text))[1].1);
    let owner = server.publish(RECORD, &claim).await;
    let digest = server
        .publish(RELEASE, &sign(&release("my-synth", owner, "1.0.0"), &[1]))
        .await;

    // A corrected text keeps the agreement, another version does not.
    let server = with(server, "1", "No spam.");
    server
        .publish(RELEASE, &sign(&release("my-synth", owner, "1.0.1"), &[1]))
        .await;
    let server = with(server, "2", "No spam, no malware");
    let next = sign(&release("my-synth", owner, "1.1.0"), &[1]);
    assert_eq!(server.refuse(RELEASE, &next).await, refused);
    server
        .publish(YANK, &sign(&yank(owner, digest, true, None), &[1]))
        .await;
    let owner = server
        .publish(RECORD, &sign(&record("my-synth", 2, Some(owner)), &[1, 2]))
        .await;

    // Each key that publishes needs an agreement.
    let policy = "No spam, no malware";
    assert_eq!(agree(&server, 1, policy, true).await, StatusCode::OK);
    let next = sign(&release("my-synth", owner, "1.1.0"), &[2]);
    assert_eq!(server.refuse(RELEASE, &next).await, refused);
    assert_eq!(agree(&server, 2, policy, true).await, StatusCode::OK);
    server.publish(RELEASE, &next).await;
    server.remove().await;
}
