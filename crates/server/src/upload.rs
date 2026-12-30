//! Reception of a release with its files
//!
//! See ADR-0003.

use crate::error::RegistryError;
use actix_multipart::{Field, Multipart};
use actix_web::rt::time::timeout;
use futures_util::{Stream, TryStreamExt};
use mmmpm_common::api::MAX_ENVELOPE_SIZE;
use mmmpm_common::crypto::{Digest, DigestBuilder};
use mmmpm_common::dsse::Envelope;
use mmmpm_common::release::Artifact;
use std::collections::BTreeMap;
use std::fmt::Display;
use std::io::Write;
use std::time::Duration;
use tempfile::{NamedTempFile, TempPath};

/// Longest time without any data before the server gives up
const MAX_PAUSE: Duration = Duration::from_secs(60);
/// Slowest average speed of an upload, about 1 Mbit/s
const MIN_BYTES_PER_SECOND: u64 = 128 * 1024;
/// Name of the first part of the request
const ENVELOPE_PART: &str = "envelope";

/// All files of a release in temporary files, with verified digests and sizes
///
/// The files are closed, because a release can have more files than a process can open.
#[derive(Debug)]
pub struct ReceivedFiles(pub(crate) BTreeMap<Digest, TempPath>);

/// Read the envelope, which has to be the first part.
pub async fn receive_envelope(parts: &mut Multipart) -> Result<Envelope, RegistryError> {
    let mut field = next(parts)
        .await?
        .filter(|field| field.name() == Some(ENVELOPE_PART))
        .ok_or_else(|| {
            RegistryError::Request(format!("The first part has to be '{ENVELOPE_PART}'"))
        })?;
    let mut json = Vec::new();
    while let Some(chunk) = next(&mut field).await? {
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
///
/// The time is limited, so that nobody can keep the place of an upload without sending.
pub async fn receive_files(
    parts: &mut Multipart,
    artifacts: &[Artifact],
) -> Result<ReceivedFiles, RegistryError> {
    let size: u64 = artifacts.iter().map(|artifact| artifact.size).sum();
    let limit = MAX_PAUSE + Duration::from_secs(size / MIN_BYTES_PER_SECOND);
    timeout(limit, receive_all(parts, artifacts))
        .await
        .map_err(|_| RegistryError::TooSlow)?
}

async fn receive_all(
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
    while let Some(field) = next(parts).await? {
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

/// Write a part to a temporary file, which is deleted when its path is dropped.
async fn receive_file(
    mut field: Field,
    digest: Digest,
    size: u64,
) -> Result<TempPath, RegistryError> {
    let mut file = NamedTempFile::new().map_err(RegistryError::TemporaryFile)?;
    let mut builder = DigestBuilder::default();
    let mut remaining = size;
    while let Some(chunk) = next(&mut field).await? {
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
    Ok(file.into_temp_path())
}

/// Read the rest of a request that is already answered, up to `limit` bytes.
///
/// Most clients read the answer only after they sent everything. If the server closed the
/// connection before, they would report a broken connection instead of the reason.
pub async fn discard(parts: &mut Multipart, limit: u64) {
    let mut remaining = limit;
    while let Ok(Some(mut field)) = next(parts).await {
        while let Ok(Some(chunk)) = next(&mut field).await {
            match remaining.checked_sub(chunk.len() as u64) {
                Some(rest) => remaining = rest,
                None => return,
            }
        }
    }
}

/// Next part of a request, or next piece of a part
async fn next<T, E: Display>(
    stream: &mut (impl Stream<Item = Result<T, E>> + Unpin),
) -> Result<Option<T>, RegistryError> {
    timeout(MAX_PAUSE, stream.try_next())
        .await
        .map_err(|_| RegistryError::TooSlow)?
        .map_err(unreadable)
}

fn unreadable(error: impl Display) -> RegistryError {
    RegistryError::Request(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::stream;

    #[actix_web::test]
    async fn stalled_upload_ends() {
        tokio::time::pause();
        let mut silent = stream::pending::<Result<(), String>>();
        assert!(matches!(
            next(&mut silent).await,
            Err(RegistryError::TooSlow)
        ));
    }
}
