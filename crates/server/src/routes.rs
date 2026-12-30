//! HTTP interface, described in `docs/spec`

use crate::confirm::{error_page, success_page, Confirmation, Link, CONTENT_SECURITY_POLICY};
use crate::error::{with_sources, RegistryError};
use crate::protection::Admitted;
use crate::registry::{Download, Registry, ReleaseCheck, Stored};
use crate::upload::{discard, receive_envelope, receive_files};
use actix_multipart::Multipart;
use actix_web::body::SizedStream;
use actix_web::http::header::{self, CacheControl, CacheDirective};
use actix_web::http::StatusCode;
use actix_web::{get, post, web, HttpRequest, HttpResponse, ResponseError};
use mmmpm_common::api::{ApiError, Published, MAX_ENVELOPE_SIZE};
use mmmpm_common::crypto::{Digest, PublicKey};
use mmmpm_common::dsse::Envelope;

/// Seconds for which an answer that never changes can be cached
const IMMUTABLE_MAX_AGE: u32 = 365 * 24 * 60 * 60;

/// Add all routes to an application that has a [`Registry`] as data.
pub fn configure(config: &mut web::ServiceConfig) {
    config
        .app_data(
            web::JsonConfig::default()
                .limit(MAX_ENVELOPE_SIZE)
                .error_handler(|error, _| RegistryError::Request(error.to_string()).into()),
        )
        .service(health)
        .service(confirmation_page)
        .service(confirm)
        .service(policy)
        .service(
            web::scope("/v1")
                .service(limits)
                .service(key_status)
                .service(publish_name_record)
                .service(publish_release)
                .service(publish_yank)
                .service(name_records)
                .service(work)
                .service(release)
                .service(blob),
        );
}

#[get("/health")]
async fn health(registry: web::Data<Registry>) -> Result<HttpResponse, RegistryError> {
    registry.ping().await?;
    Ok(HttpResponse::Ok().json(serde_json::json!({ "status": "ok" })))
}

#[get("/limits")]
async fn limits(registry: web::Data<Registry>) -> HttpResponse {
    HttpResponse::Ok().json(registry.limits())
}

#[get("/keys/{key}")]
async fn key_status(
    registry: web::Data<Registry>,
    key: web::Path<String>,
) -> Result<HttpResponse, RegistryError> {
    Ok(HttpResponse::Ok().json(registry.key_status(&parse_key(&key)?).await?))
}

/// Page for the browser of an author, see `confirm`
#[get("/confirm")]
async fn confirmation_page(
    registry: web::Data<Registry>,
    query: Result<web::Query<Link>, actix_web::Error>,
) -> HttpResponse {
    let page = async {
        let link = query.map_err(|error| RegistryError::Request(error.to_string()))?;
        let page = registry.confirmation_page(&link).await?;
        Ok((StatusCode::OK, page.unwrap_or_else(success_page)))
    };
    answer_browser(page.await)
}

/// Policy of the registry
#[get("/policy")]
async fn policy(registry: web::Data<Registry>) -> HttpResponse {
    registry.policy().map_or_else(
        || {
            html(
                StatusCode::NOT_FOUND,
                error_page("This registry has no policy."),
            )
        },
        |policy| html(StatusCode::OK, policy.page()),
    )
}

#[post("/confirm")]
async fn confirm(
    admitted: Result<Admitted, RegistryError>,
    registry: web::Data<Registry>,
    request: HttpRequest,
    confirmation: web::Form<Confirmation>,
) -> HttpResponse {
    let page = async {
        admitted?;
        let (confirmed, page) = registry.confirm(&confirmation, &request).await?;
        let status = if confirmed {
            StatusCode::OK
        } else {
            StatusCode::FORBIDDEN
        };
        Ok((status, page))
    };
    answer_browser(page.await)
}

/// Answer with a page, also after an error.
fn answer_browser(page: Result<(StatusCode, String), RegistryError>) -> HttpResponse {
    let (status, page) = page.unwrap_or_else(|error| {
        log_internal(&error);
        (error.status_code(), error_page(&error.to_string()))
    });
    html(status, page)
}

fn html(status: StatusCode, page: String) -> HttpResponse {
    HttpResponse::build(status)
        .insert_header(header::ContentType::html())
        .insert_header((header::CONTENT_SECURITY_POLICY, CONTENT_SECURITY_POLICY))
        .insert_header((header::CACHE_CONTROL, "no-store"))
        .body(page)
}

#[post("/publish/name-record")]
async fn publish_name_record(
    _: Admitted,
    registry: web::Data<Registry>,
    envelope: web::Json<Envelope>,
) -> Result<HttpResponse, RegistryError> {
    registry.publish_name_record(&envelope).await.map(published)
}

#[post("/publish/yank")]
async fn publish_yank(
    _: Admitted,
    registry: web::Data<Registry>,
    envelope: web::Json<Envelope>,
) -> Result<HttpResponse, RegistryError> {
    registry.publish_yank(&envelope).await.map(published)
}

#[post("/publish/release")]
async fn publish_release(
    _: Admitted,
    registry: web::Data<Registry>,
    request: HttpRequest,
    mut parts: Multipart,
) -> Result<HttpResponse, RegistryError> {
    let stored = receive_release(&registry, &request, &mut parts).await;
    if !matches!(stored, Ok(Stored::New(_))) {
        discard(&mut parts, registry.limits().release).await;
    }
    stored.map(published)
}

/// Read a release and its files. The files are only read if the release is valid.
async fn receive_release(
    registry: &Registry,
    request: &HttpRequest,
    parts: &mut Multipart,
) -> Result<Stored, RegistryError> {
    let envelope = receive_envelope(parts).await?;
    match registry.check_release(&envelope).await? {
        ReleaseCheck::Before(digest) => Ok(Stored::Before(digest)),
        ReleaseCheck::New(verified) => {
            let _upload = registry.start_upload(&verified.release().name, request)?;
            let files = receive_files(parts, &verified.release().artifacts).await?;
            registry.publish_release(&envelope, files).await
        }
    }
}

#[get("/works/{name}")]
async fn work(
    registry: web::Data<Registry>,
    name: web::Path<String>,
) -> Result<HttpResponse, RegistryError> {
    Ok(HttpResponse::Ok().json(registry.work(&name).await?))
}

#[get("/works/{name}/records")]
async fn name_records(
    registry: web::Data<Registry>,
    name: web::Path<String>,
) -> Result<HttpResponse, RegistryError> {
    Ok(HttpResponse::Ok().json(registry.name_records(&name).await?))
}

#[get("/releases/{digest}")]
async fn release(
    registry: web::Data<Registry>,
    digest: web::Path<String>,
) -> Result<HttpResponse, RegistryError> {
    let envelope = registry.release(&parse_digest(&digest)?).await?;
    Ok(HttpResponse::Ok().insert_header(immutable()).json(envelope))
}

#[get("/blobs/{digest}")]
async fn blob(
    registry: web::Data<Registry>,
    digest: web::Path<String>,
) -> Result<HttpResponse, RegistryError> {
    match registry.download(&parse_digest(&digest)?).await? {
        Download::Redirect(url) => Ok(HttpResponse::TemporaryRedirect()
            .insert_header((header::LOCATION, url))
            .finish()),
        // Authors choose the content, so a browser must not interpret it.
        Download::File(file) => Ok(HttpResponse::Ok()
            .insert_header(immutable())
            .insert_header(header::ContentType::octet_stream())
            .insert_header((header::X_CONTENT_TYPE_OPTIONS, "nosniff"))
            .body(SizedStream::new(file.size, file.content))),
    }
}

fn parse_key(text: &str) -> Result<PublicKey, RegistryError> {
    text.parse()
        .map_err(|error| RegistryError::Request(with_sources(&error)))
}

fn parse_digest(text: &str) -> Result<Digest, RegistryError> {
    text.parse()
        .map_err(|error| RegistryError::Request(with_sources(&error)))
}

/// Header for content that is addressed by its digest
fn immutable() -> CacheControl {
    CacheControl(vec![
        CacheDirective::Public,
        CacheDirective::MaxAge(IMMUTABLE_MAX_AGE),
        CacheDirective::Extension("immutable".to_string(), None),
    ])
}

fn published(stored: Stored) -> HttpResponse {
    match stored {
        Stored::New(digest) => HttpResponse::Created().json(Published { digest }),
        Stored::Before(digest) => HttpResponse::Ok().json(Published { digest }),
    }
}

/// Status and identifier with which an error is answered
fn classify(error: &RegistryError) -> (StatusCode, &'static str) {
    use RegistryError::*;
    match error {
        Request(_) => (StatusCode::BAD_REQUEST, "invalid_request"),
        Envelope(_) => (StatusCode::UNPROCESSABLE_ENTITY, "invalid_envelope"),
        Name(_) => (StatusCode::UNPROCESSABLE_ENTITY, "invalid_name"),
        NameRecord(_) | NextNameRecord(_) => {
            (StatusCode::UNPROCESSABLE_ENTITY, "invalid_name_record")
        }
        Release(_) => (StatusCode::UNPROCESSABLE_ENTITY, "invalid_release"),
        CreatedAt(_) => (StatusCode::UNPROCESSABLE_ENTITY, "invalid_time"),
        UnknownDependency(_) => (StatusCode::UNPROCESSABLE_ENTITY, "unknown_dependency"),
        ResetForbidden => (StatusCode::FORBIDDEN, "reset_forbidden"),
        NameTaken(_) | ModuleTaken { .. } => (StatusCode::CONFLICT, "name_taken"),
        RecordNotLatest { .. } | OwnerNotLatest { .. } => {
            (StatusCode::CONFLICT, "name_record_not_latest")
        }
        VersionExists { .. } => (StatusCode::CONFLICT, "version_exists"),
        YankNotLatest => (StatusCode::CONFLICT, "yank_not_latest"),
        Yank(_) => (StatusCode::UNPROCESSABLE_ENTITY, "invalid_yank"),
        Blocked { .. } => (StatusCode::FORBIDDEN, "name_blocked"),
        Removed { .. } => (StatusCode::GONE, "release_removed"),
        // Only the commands of the operator have these errors.
        NoReset => (StatusCode::UNPROCESSABLE_ENTITY, "invalid_name_record"),
        UnknownVersion { .. } => (StatusCode::NOT_FOUND, "unknown_version"),
        KeyNotConfirmed { .. } => (StatusCode::FORBIDDEN, "key_not_confirmed"),
        ConfirmationLink => (StatusCode::FORBIDDEN, "invalid_confirmation"),
        PolicyNotAgreed { .. } => (StatusCode::FORBIDDEN, "policy_not_agreed"),
        Confirmation(_) | Turnstile(_) => (StatusCode::BAD_GATEWAY, "confirmation_failed"),
        RateLimited(_) => (StatusCode::TOO_MANY_REQUESTS, "rate_limited"),
        TooSlow => (StatusCode::REQUEST_TIMEOUT, "too_slow"),
        TooManyUploads => (StatusCode::TOO_MANY_REQUESTS, "too_many_uploads"),
        Paused(_) => (StatusCode::SERVICE_UNAVAILABLE, "paused"),
        PackageFull { .. } => (StatusCode::PAYLOAD_TOO_LARGE, "package_full"),
        RegistryFull => (StatusCode::INSUFFICIENT_STORAGE, "registry_full"),
        UnknownName(_) => (StatusCode::NOT_FOUND, "unknown_name"),
        UnknownFile(_) => (StatusCode::NOT_FOUND, "unknown_file"),
        TooLarge(_) => (StatusCode::PAYLOAD_TOO_LARGE, "too_large"),
        MissingArtifact(_) | UnexpectedPart(_) | ArtifactMismatch(_) => {
            (StatusCode::UNPROCESSABLE_ENTITY, "invalid_artifacts")
        }
        UnknownRelease(_) => (StatusCode::NOT_FOUND, "unknown_release"),
        Database(_) | Storage(_) | TemporaryFile(_) | StoredDigest(_) | StoredVersion(_)
        | StoredRecord(_) | NoStoredRecord(_) => (StatusCode::INTERNAL_SERVER_ERROR, "internal"),
    }
}

/// Show the cause of an internal error, which is for the operator only.
fn log_internal(error: &RegistryError) {
    match error {
        RegistryError::Paused(_) => {}
        RegistryError::Turnstile(code) => eprintln!("Turnstile refused the check: {code}"),
        error if classify(error).0.is_server_error() => eprintln!("{}", with_sources(error)),
        _ => {}
    }
}

impl ResponseError for RegistryError {
    fn status_code(&self) -> StatusCode {
        classify(self).0
    }

    fn error_response(&self) -> HttpResponse {
        let (status, code) = classify(self);
        log_internal(self);
        let mut response = HttpResponse::build(status);
        if let RegistryError::RateLimited(seconds) = self {
            response.insert_header((header::RETRY_AFTER, seconds.to_string()));
        }
        response.json(ApiError {
            code: code.to_string(),
            message: self.to_string(),
        })
    }
}
