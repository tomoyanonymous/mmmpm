//! Files of releases, stored under their digests
//!
//! See ADR-0003.

use futures_util::stream::BoxStream;
use futures_util::StreamExt;
use mmmpm_common::crypto::Digest;
use object_store::buffered::BufWriter;
use object_store::local::LocalFileSystem;
use object_store::path::Path;
use object_store::prefix::PrefixStore;
use object_store::{parse_url_opts, ObjectStore, ObjectStoreExt};
use std::sync::Arc;
use thiserror::Error;
use tokio::io::AsyncWriteExt;

/// Reason why the storage cannot be used
#[derive(Debug, Error)]
pub enum StorageError {
    #[error("Failed to create the directory '{directory}'")]
    CreateDirectory {
        directory: String,
        source: std::io::Error,
    },
    #[error("'{location}' is not a valid URL of a storage")]
    Url {
        location: String,
        source: url::ParseError,
    },
    #[error("Failed to store a file")]
    Write(#[source] std::io::Error),
    #[error(transparent)]
    Store(#[from] object_store::Error),
}

/// Content of a stored file
pub struct StoredFile {
    pub size: u64,
    pub content: BoxStream<'static, object_store::Result<bytes::Bytes>>,
}

/// Place where files are stored
#[derive(Debug, Clone)]
pub struct Storage(Arc<dyn ObjectStore>);

impl Storage {
    /// Open a local directory, or a URL such as `s3://bucket/path`.
    ///
    /// `options` configures the service behind a URL, for example with `AWS_ACCESS_KEY_ID`.
    /// Unknown options are ignored, so all environment variables can be passed.
    pub fn open(
        location: &str,
        options: impl IntoIterator<Item = (String, String)>,
    ) -> Result<Self, StorageError> {
        if location.contains("://") {
            let url = url::Url::parse(location).map_err(|source| StorageError::Url {
                location: location.to_string(),
                source,
            })?;
            let (store, prefix) = parse_url_opts(&url, options)?;
            Ok(Self(Arc::new(PrefixStore::new(store, prefix))))
        } else {
            std::fs::create_dir_all(location).map_err(|source| StorageError::CreateDirectory {
                directory: location.to_string(),
                source,
            })?;
            Ok(Self(Arc::new(LocalFileSystem::new_with_prefix(location)?)))
        }
    }

    /// Store a file whose digest was verified. A file that exists is kept.
    pub async fn add(&self, digest: &Digest, file: std::fs::File) -> Result<(), StorageError> {
        let path = path(digest);
        match self.0.head(&path).await {
            Ok(_) => return Ok(()),
            Err(object_store::Error::NotFound { .. }) => {}
            Err(error) => return Err(error.into()),
        }
        let mut file = tokio::fs::File::from_std(file);
        // The object appears only after the shutdown, so an interrupted copy leaves nothing.
        let mut writer = BufWriter::new(self.0.clone(), path);
        let copied = match tokio::io::copy(&mut file, &mut writer).await {
            Ok(_) => writer.shutdown().await,
            Err(error) => {
                writer.abort().await?;
                Err(error)
            }
        };
        copied.map_err(StorageError::Write)
    }

    /// Delete a file, and tell whether it existed.
    pub async fn remove(&self, digest: &Digest) -> Result<bool, StorageError> {
        let path = path(digest);
        match self.0.head(&path).await {
            Ok(_) => Ok(self.0.delete(&path).await.map(|()| true)?),
            Err(object_store::Error::NotFound { .. }) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    /// Read a file, if it exists.
    pub async fn get(&self, digest: &Digest) -> Result<Option<StoredFile>, StorageError> {
        match self.0.get(&path(digest)).await {
            Ok(result) => Ok(Some(StoredFile {
                size: result.meta.size,
                content: result.into_stream().boxed(),
            })),
            Err(object_store::Error::NotFound { .. }) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
}

/// `sha256/<hex>` for `sha256:<hex>`
pub fn path(digest: &Digest) -> Path {
    Path::from(digest.to_string().replace(':', "/"))
}
