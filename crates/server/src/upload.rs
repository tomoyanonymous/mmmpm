//! Reception of a release with its files
//!
//! See ADR-0003.

use crate::error::RegistryError;
use actix_multipart::{Field, Multipart};
use futures_util::TryStreamExt;
use mmmpm_common::crypto::{Digest, DigestBuilder};
use mmmpm_common::dsse::Envelope;
use mmmpm_common::release::{Artifact, ArtifactKind};
use std::collections::BTreeMap;
use std::io::{Seek, SeekFrom, Write};

/// Name of the first part of the request
const ENVELOPE_PART: &str = "envelope";

/// Size limit of the envelope in bytes, also for requests that consist only of an envelope
pub const MAX_ENVELOPE_SIZE: usize = 256 * 1024;

/// Size limits of the files of a release in bytes
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Limit of the package archive
    pub package: u64,
    /// Limit of all files together
    pub release: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            package: 10 * 1024 * 1024,
            release: 1024 * 1024 * 1024,
        }
    }
}

impl Limits {
    /// Compare the signed sizes with the limits.
    pub fn check(&self, artifacts: &[Artifact]) -> Result<(), RegistryError> {
        let total = artifacts.iter().fold(0, |total: u64, artifact| {
            total.saturating_add(artifact.size)
        });
        let package_too_large = artifacts
            .iter()
            .any(|artifact| artifact.kind == ArtifactKind::Package && artifact.size > self.package);
        if package_too_large {
            Err(RegistryError::PackageTooLarge(self.package))
        } else if total > self.release {
            Err(RegistryError::ReleaseTooLarge(self.release))
        } else {
            Ok(())
        }
    }
}

/// All files of a release in temporary files, with verified digests and sizes
#[derive(Debug)]
pub struct ReceivedFiles(pub(crate) BTreeMap<Digest, std::fs::File>);

/// Read the envelope, which has to be the first part.
pub async fn receive_envelope(parts: &mut Multipart) -> Result<Envelope, RegistryError> {
    let mut field = parts
        .try_next()
        .await
        .map_err(unreadable)?
        .filter(|field| field.name() == Some(ENVELOPE_PART))
        .ok_or_else(|| {
            RegistryError::Request(format!("The first part has to be '{ENVELOPE_PART}'"))
        })?;
    let mut json = Vec::new();
    while let Some(chunk) = field.try_next().await.map_err(unreadable)? {
        if json.len() + chunk.len() > MAX_ENVELOPE_SIZE {
            return Err(RegistryError::Request(
                "The envelope is too large".to_string(),
            ));
        }
        json.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&json).map_err(unreadable)
}

/// Read one part for each file. Equal files have only one part.
pub async fn receive_files(
    parts: &mut Multipart,
    artifacts: &[Artifact],
) -> Result<ReceivedFiles, RegistryError> {
    let expected: BTreeMap<Digest, u64> = artifacts
        .iter()
        .map(|artifact| (artifact.digest, artifact.size))
        .collect();
    // One digest cannot have two sizes, so at least one of them is wrong.
    if let Some(artifact) = artifacts
        .iter()
        .find(|artifact| expected[&artifact.digest] != artifact.size)
    {
        return Err(RegistryError::ArtifactMismatch(artifact.digest));
    }

    let mut received = BTreeMap::new();
    while let Some(field) = parts.try_next().await.map_err(unreadable)? {
        let name = field.name().unwrap_or_default().to_string();
        let (digest, size) = name
            .parse::<Digest>()
            .ok()
            .filter(|digest| !received.contains_key(digest))
            .and_then(|digest| expected.get(&digest).map(|size| (digest, *size)))
            .ok_or(RegistryError::UnexpectedPart(name))?;
        received.insert(digest, receive_file(field, digest, size).await?);
    }
    expected
        .keys()
        .find(|digest| !received.contains_key(digest))
        .map_or(Ok(ReceivedFiles(received)), |digest| {
            Err(RegistryError::MissingArtifact(*digest))
        })
}

/// Write a part to a temporary file, which disappears when it is closed.
async fn receive_file(
    mut field: Field,
    digest: Digest,
    size: u64,
) -> Result<std::fs::File, RegistryError> {
    let mut file = tempfile::tempfile().map_err(RegistryError::TemporaryFile)?;
    let mut builder = DigestBuilder::default();
    let mut remaining = size;
    while let Some(chunk) = field.try_next().await.map_err(unreadable)? {
        remaining = remaining
            .checked_sub(chunk.len() as u64)
            .ok_or(RegistryError::ArtifactMismatch(digest))?;
        builder.update(&chunk);
        file.write_all(&chunk)
            .map_err(RegistryError::TemporaryFile)?;
    }
    if remaining != 0 || builder.finish() != digest {
        return Err(RegistryError::ArtifactMismatch(digest));
    }
    file.seek(SeekFrom::Start(0))
        .map_err(RegistryError::TemporaryFile)?;
    Ok(file)
}

/// Read the rest of a request that is already answered, up to `limit` bytes.
///
/// Most clients read the answer only after they sent everything. If the server closed the
/// connection before, they would report a broken connection instead of the reason.
pub async fn discard(parts: &mut Multipart, limit: u64) {
    let mut remaining = limit;
    while let Ok(Some(mut field)) = parts.try_next().await {
        while let Ok(Some(chunk)) = field.try_next().await {
            match remaining.checked_sub(chunk.len() as u64) {
                Some(rest) => remaining = rest,
                None => return,
            }
        }
    }
}

fn unreadable(error: impl std::fmt::Display) -> RegistryError {
    RegistryError::Request(error.to_string())
}
