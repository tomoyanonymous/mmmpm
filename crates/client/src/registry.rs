//! Access to a registry
//!
//! The registry is not trusted: signatures and digests are verified here again.

use crate::error::{FileError, FileOperation};
use crate::http::{http_client, HttpClientError};
use bytes::Bytes;
use ed25519_dalek::SigningKey;
use futures_util::{stream, Stream, TryFutureExt, TryStreamExt};
use mmmpm_common::api::{ApiError, KeyStatus, Limits, Published, Work};
use mmmpm_common::confirmation::ConfirmationRequest;
use mmmpm_common::crypto::{Digest, DigestBuilder, PublicKey};
use mmmpm_common::dsse::{Envelope, EnvelopeError};
use mmmpm_common::name_record::{NameHistory, NameRecordError};
use mmmpm_common::release::Artifact;
use mmmpm_common::PackageLock;

use reqwest::multipart::{Form, Part};
use reqwest::{Body, Client, Response, StatusCode};
use serde::de::DeserializeOwned;
use std::env;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use thiserror::Error;
use tokio::fs::File;
use tokio_util::io::ReaderStream;
use url::Url;

/// Environment variable that selects the registry
const REGISTRY_ENV: &str = "MMMPM_REGISTRY";
const DEFAULT_REGISTRY: &str = "https://registry.mimium.org";

/// Failure of a request to a registry
#[derive(Debug, Error)]
pub enum RegistryError {
    #[error("'{0}' is not the http or https URL of a registry")]
    InvalidUrl(String),
    // The URL is left out, so that the password does not get into a log.
    #[error("The URL of a registry must not contain a user name or a password, because it is written to mmmpm.lock and to signed records")]
    Credentials,
    #[error(transparent)]
    Client(#[from] HttpClientError),
    #[error("Failed to reach the registry {registry}")]
    Request {
        registry: String,
        source: reqwest::Error,
    },
    #[error("The registry {registry} refused the request: {message}")]
    Refused { registry: String, message: String },
    #[error("The registry {registry} answered with the status {status}")]
    Status {
        registry: String,
        status: StatusCode,
    },
    #[error("The registry {registry} sent invalid name records")]
    NameRecords {
        registry: String,
        source: NameRecordError,
    },
    #[error(
        "The project uses the registry {locked}, not {selected}. To change it, delete mmmpm.lock"
    )]
    OtherRegistry { locked: String, selected: String },
    #[error("The registry {registry} sent wrong content for the file {digest}")]
    Content { registry: String, digest: Digest },
    #[error(transparent)]
    File(#[from] FileError),
    #[error("Failed to write the request")]
    Serialize(#[from] serde_json::Error),
}

/// File that is sent with a release
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upload {
    /// Digest of the file, which names its part of the request
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
}

/// Connection to a registry
#[derive(Debug, Clone)]
pub struct Registry {
    url: String,
    client: Client,
}

impl Registry {
    /// Use `url`, or else `MMMPM_REGISTRY`, or else the default registry.
    pub fn select(url: Option<&str>) -> Result<Self, RegistryError> {
        let url = url
            .map(str::to_string)
            .or_else(|| env::var(REGISTRY_ENV).ok())
            .unwrap_or_else(|| DEFAULT_REGISTRY.to_string());
        let parsed = Url::parse(&url);
        if parsed
            .as_ref()
            .is_ok_and(|parsed| !parsed.username().is_empty() || parsed.password().is_some())
        {
            return Err(RegistryError::Credentials);
        }
        let valid = parsed.is_ok_and(|parsed| {
            matches!(parsed.scheme(), "http" | "https")
                && parsed.query().is_none()
                && parsed.fragment().is_none()
        });
        if !valid {
            return Err(RegistryError::InvalidUrl(url));
        }
        Ok(Self {
            url: url.trim_end_matches('/').to_string(),
            client: http_client()?,
        })
    }

    /// Use the registry of a project: the one in its lock file, or else like [`Registry::select`].
    pub fn for_project(url: Option<&str>, lock: &PackageLock) -> Result<Self, RegistryError> {
        let Some(locked) = lock.registry() else {
            return Self::select(url);
        };
        let locked = Self::select(Some(locked))?;
        let selected = url.map(|url| Self::select(Some(url))).transpose()?;
        match selected {
            Some(selected) if selected.url != locked.url => Err(RegistryError::OtherRegistry {
                locked: locked.url,
                selected: selected.url,
            }),
            _ => Ok(locked),
        }
    }

    /// URL that identifies the registry in name records.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Verified owners of a name, or `None` if it is not registered.
    pub async fn name_history(&self, name: &str) -> Result<Option<NameHistory>, RegistryError> {
        let envelopes: Option<Vec<Envelope>> = self.get(&format!("works/{name}/records")).await?;
        envelopes
            .map(|envelopes| {
                NameHistory::verify(&self.url, name, &envelopes).map_err(|source| {
                    RegistryError::NameRecords {
                        registry: self.url.clone(),
                        source,
                    }
                })
            })
            .transpose()
    }

    /// Releases of a name, or `None` if it is not registered.
    pub async fn work(&self, name: &str) -> Result<Option<Work>, RegistryError> {
        self.get(&format!("works/{name}")).await
    }

    /// Release with its signatures, or `None` if the registry does not have it.
    pub async fn release(&self, digest: &Digest) -> Result<Option<Envelope>, RegistryError> {
        self.get(&format!("releases/{digest}")).await
    }

    /// Download a file of a release to `target`, and check that it is the signed content.
    pub async fn download(&self, artifact: &Artifact, target: &Path) -> Result<(), RegistryError> {
        let request = self
            .client
            .get(self.endpoint(&format!("blobs/{}", artifact.digest)));
        let response = self.send(request).await?;
        if !response.status().is_success() {
            return Err(self.refusal(response).await);
        }
        let wrong_content = || RegistryError::Content {
            registry: self.url.clone(),
            digest: artifact.digest,
        };
        let mut file =
            std::fs::File::create(target).map_err(FileError::at(FileOperation::Create, target))?;
        let mut content = response.bytes_stream();
        let mut digest = DigestBuilder::default();
        let mut remaining = artifact.size;
        while let Some(part) = content
            .try_next()
            .await
            .map_err(|source| self.failed(source))?
        {
            remaining = remaining
                .checked_sub(part.len() as u64)
                .ok_or_else(wrong_content)?;
            digest.update(&part);
            file.write_all(&part)
                .map_err(FileError::at(FileOperation::Write, target))?;
        }
        if remaining == 0 && digest.finish() == artifact.digest {
            Ok(())
        } else {
            Err(wrong_content())
        }
    }

    /// What is missing before a key can publish.
    pub async fn key_status(&self, key: &PublicKey) -> Result<KeyStatus, RegistryError> {
        let request = self.client.get(self.endpoint(&format!("keys/{key}")));
        self.answer(self.send(request).await?).await
    }

    /// Page on which the owner of a key confirms it, and agrees to this text of the policy.
    pub fn confirmation_url(
        &self,
        key: &SigningKey,
        policy: Option<Digest>,
    ) -> Result<String, EnvelopeError> {
        let public = PublicKey::from(key);
        let signature = ConfirmationRequest::new(self.url.clone(), public, policy).sign(key)?;
        Ok(format!(
            "{}/confirm?key={public}&signature={signature}",
            self.url
        ))
    }

    /// Size limits of the registry.
    pub async fn limits(&self) -> Result<Limits, RegistryError> {
        let request = self.client.get(self.endpoint("limits"));
        self.answer(self.send(request).await?).await
    }

    /// Register a name.
    pub async fn publish_name_record(
        &self,
        envelope: &Envelope,
    ) -> Result<Published, RegistryError> {
        let request = self
            .client
            .post(self.endpoint("publish/name-record"))
            .json(envelope);
        self.answer(self.send(request).await?).await
    }

    /// Withdraw a release, or allow it again.
    pub async fn publish_yank(&self, envelope: &Envelope) -> Result<Published, RegistryError> {
        let request = self
            .client
            .post(self.endpoint("publish/yank"))
            .json(envelope);
        self.answer(self.send(request).await?).await
    }

    /// Publish a release with its files.
    pub async fn publish_release(
        &self,
        envelope: &Envelope,
        files: &[Upload],
    ) -> Result<Published, RegistryError> {
        let mut form = Form::new().text("envelope", serde_json::to_string(envelope)?);
        for upload in files {
            let body = Body::wrap_stream(read_file(upload.path.clone()));
            form = form.part(
                upload.name.clone(),
                Part::stream_with_length(body, upload.size),
            );
        }
        let request = self
            .client
            .post(self.endpoint("publish/release"))
            .multipart(form);
        self.answer(self.send(request).await?).await
    }

    fn endpoint(&self, path: &str) -> String {
        format!("{}/v1/{path}", self.url)
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<Option<T>, RegistryError> {
        let response = self.send(self.client.get(self.endpoint(path))).await?;
        if response.status() == StatusCode::NOT_FOUND {
            // Any web server can answer with this status, but only a registry explains it.
            return match self.answer::<T>(response).await {
                Err(RegistryError::Refused { .. }) => Ok(None),
                other => other.map(Some),
            };
        }
        self.answer(response).await.map(Some)
    }

    async fn send(&self, request: reqwest::RequestBuilder) -> Result<Response, RegistryError> {
        request.send().await.map_err(|source| self.failed(source))
    }

    async fn answer<T: DeserializeOwned>(&self, response: Response) -> Result<T, RegistryError> {
        let status = response.status();
        if status.is_success() {
            return response.json().await.map_err(|source| self.failed(source));
        }
        Err(self.refusal(response).await)
    }

    async fn refusal(&self, response: Response) -> RegistryError {
        let status = response.status();
        let registry = self.url.clone();
        match response.json::<ApiError>().await {
            Ok(error) => RegistryError::Refused {
                registry,
                message: error.message,
            },
            Err(_) => RegistryError::Status { registry, status },
        }
    }

    fn failed(&self, source: reqwest::Error) -> RegistryError {
        RegistryError::Request {
            registry: self.url.clone(),
            source,
        }
    }
}

/// Content of a file, which is opened only when it is needed.
///
/// A release can have more files than a process can open at the same time.
fn read_file(path: PathBuf) -> impl Stream<Item = io::Result<Bytes>> {
    let opened = File::open(path.clone()).map_ok(ReaderStream::new);
    // The answer to the request does not tell otherwise which file is the reason.
    stream::once(opened).try_flatten().map_err(move |error| {
        io::Error::new(
            error.kind(),
            format!("Failed to read {}: {error}", path.display()),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_file_decides_the_registry() {
        let lock: PackageLock =
            toml::from_str("version = 1\n[[package]]\nname = \"a\"\nversion = \"1.0.0\"\nsource = \"registry+https://locked.example\"\n")
                .unwrap();
        let url = |flag| Registry::for_project(flag, &lock).map(|registry| registry.url);
        assert_eq!(url(None).unwrap(), "https://locked.example");
        assert_eq!(
            url(Some("https://locked.example/")).unwrap(),
            "https://locked.example"
        );
        assert!(matches!(
            url(Some("https://other.example")),
            Err(RegistryError::OtherRegistry { .. })
        ));
    }

    #[test]
    fn url_has_one_spelling() {
        let url = |text| Registry::select(Some(text)).map(|registry| registry.url);
        assert_eq!(url("https://example.com/").unwrap(), "https://example.com");
        ["example.com", "ftp://example.com", "https://example.com/?a"]
            .iter()
            .for_each(|text| {
                assert!(matches!(url(text), Err(RegistryError::InvalidUrl(_))));
            });
        [
            "https://bob:secret@example.com",
            "https://token@example.com",
            "https://:secret@example.com",
        ]
        .iter()
        .for_each(|text| {
            let error = url(text).unwrap_err().to_string();
            assert!(error.contains("must not contain"), "{error}");
            assert!(!error.contains("secret"), "{error}");
        });
    }
}
