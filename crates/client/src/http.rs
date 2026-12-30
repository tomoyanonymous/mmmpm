//! Connections with HTTP and HTTPS

use reqwest::Client;
use thiserror::Error;

/// Failure to load what HTTPS needs
#[derive(Debug, Error)]
#[error("Failed to prepare secure connections. The certificates of your system may be missing, which most Linux systems have in the package ca-certificates")]
pub struct HttpClientError(#[from] reqwest::Error);

/// Create a client that trusts the certificates of the system.
pub fn http_client() -> Result<Client, HttpClientError> {
    Ok(Client::builder().build()?)
}
