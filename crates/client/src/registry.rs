//! Access to a registry
//!
//! The registry is not trusted: signatures and digests are verified here again.

use bytes::Bytes;
use futures_util::{stream, Stream, TryFutureExt, TryStreamExt};
use mmmpm_common::api::{ApiError, Limits, Published, Work};
use mmmpm_common::dsse::Envelope;
use mmmpm_common::name_record::{NameHistory, NameRecordError};

use reqwest::multipart::{Form, Part};
use reqwest::{Body, Client, Response, StatusCode};
use serde::de::DeserializeOwned;
use std::env;
use std::io;
use std::path::PathBuf;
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
        let valid = Url::parse(&url).is_ok_and(|parsed| {
            matches!(parsed.scheme(), "http" | "https")
                && parsed.query().is_none()
                && parsed.fragment().is_none()
        });
        if !valid {
            return Err(RegistryError::InvalidUrl(url));
        }
        Ok(Self {
            url: url.trim_end_matches('/').to_string(),
            client: Client::new(),
        })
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
        let registry = self.url.clone();
        Err(match response.json::<ApiError>().await {
            Ok(error) => RegistryError::Refused {
                registry,
                message: error.message,
            },
            Err(_) => RegistryError::Status { registry, status },
        })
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
    fn url_has_one_spelling() {
        let url = |text| Registry::select(Some(text)).map(|registry| registry.url);
        assert_eq!(url("https://example.com/").unwrap(), "https://example.com");
        ["example.com", "ftp://example.com", "https://example.com/?a"]
            .iter()
            .for_each(|text| {
                assert!(matches!(url(text), Err(RegistryError::InvalidUrl(_))));
            });
    }
}
