//! Tests of the HTTP interface with a real database
//!
//! They need PostgreSQL. `MMMPM_TEST_DATABASE_URL` replaces the database of `docker/compose.yml`.
//! Every test creates a schema of its own, so the other tables of the database stay unchanged.

use actix_web::http::{header, Method, StatusCode};
use actix_web::{test, web, App};
use ed25519_dalek::SigningKey;
use migration::{Migrator, MigratorTrait};
use mmmpm_common::api::{ApiError, Published, Work};
use mmmpm_common::crypto::{Digest, PublicKey};
use mmmpm_common::dsse::{Envelope, Payload};
use mmmpm_common::name_record::{NameHistory, NameRecord, NameRecordVersion};
use mmmpm_common::release::{
    Artifact, ArtifactKind, Release, ReleaseDependency, ReleaseMetadata, ReleaseVersion,
    VerifiedRelease,
};
use mmmpm_server::{configure, Registry};
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DbConn};
use serde::de::DeserializeOwned;

const REGISTRY: &str = "https://registry.example.com";
const TIME: &str = "2026-12-28T00:00:00Z";
const RECORD: &str = "/v1/publish/name-record";
const RELEASE: &str = "/v1/publish/release";

/// Registry in a new schema, which is removed by [`TestRegistry::remove`]
struct TestRegistry {
    db: DbConn,
    schema: String,
    registry: web::Data<Registry>,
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
        Self {
            registry: web::Data::new(Registry::new(db.clone(), REGISTRY)),
            db,
            schema,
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
        let request = test::TestRequest::post().uri(path).set_json(envelope);
        self.request(request).await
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
        dependencies: vec![],
        artifacts: vec![Artifact {
            kind: ArtifactKind::Package,
            digest: Digest::of(b"archive"),
            size: 7,
            media_type: "application/gzip".to_string(),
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
            test::TestRequest::with_uri(RELEASE)
                .method(Method::POST)
                .set_json(sign(&release("my-synth", Digest::of(b""), "1.0.0"), &[1])),
            refusal(404, "unknown_name"),
        ),
    ];
    for (request, expected) in requests {
        assert_eq!(error(server.request(request).await), expected);
    }
    server.remove().await;
}
