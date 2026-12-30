//! Tests of the storage with a local directory and with an S3-compatible service
//!
//! `MMMPM_TEST_STORAGE` selects a bucket, such as `s3://files`, and variables such as
//! `AWS_ENDPOINT` configure the service. The default is the service of `docker/compose.yml`.

use futures_util::TryStreamExt;
use mmmpm_common::crypto::Digest;
use mmmpm_server::Storage;
use std::io::{Seek, Write};

/// Larger than one part of an upload to S3, so that the file is sent in several parts
const LARGE: usize = 25 * 1024 * 1024 + 1;

fn file(content: &[u8]) -> std::fs::File {
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(content).unwrap();
    file.rewind().unwrap();
    file
}

async fn read(storage: &Storage, digest: &Digest) -> Option<Vec<u8>> {
    let stored = storage.get(digest).await.unwrap()?;
    let content = stored.content.try_collect::<Vec<_>>().await.unwrap();
    let content = content.concat();
    assert_eq!(stored.size, content.len() as u64);
    Some(content)
}

async fn files_are_stored_once(storage: Storage) {
    // Every run uses new content, because the service can keep the files of an earlier run.
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
        .to_le_bytes();
    let large: Vec<u8> = seed.iter().copied().cycle().take(LARGE).collect();
    for content in [seed.to_vec(), large] {
        let digest = Digest::of(&content);
        assert!(read(&storage, &digest).await.is_none());
        storage.add(&digest, file(&content)).await.unwrap();
        assert!(read(&storage, &digest).await.unwrap() == content);
        // The digest was verified before, so a file that exists is not written again.
        storage.add(&digest, file(b"other")).await.unwrap();
        assert!(read(&storage, &digest).await.unwrap() == content);
    }
}

#[actix_web::test]
async fn local_directory() {
    let directory = tempfile::tempdir().unwrap();
    let storage = Storage::open(directory.path().to_str().unwrap(), []).unwrap();
    files_are_stored_once(storage).await;
}

#[actix_web::test]
#[ignore = "needs an S3-compatible service"]
async fn s3_compatible_service() {
    let bucket = std::env::var("MMMPM_TEST_STORAGE");
    let options: Vec<(String, String)> = match bucket {
        Ok(_) => std::env::vars()
            .filter(|(name, _)| name.starts_with("AWS_"))
            .collect(),
        Err(_) => [
            ("AWS_ENDPOINT", "http://localhost:9000"),
            ("AWS_ALLOW_HTTP", "true"),
            ("AWS_REGION", "us-east-1"),
            ("AWS_ACCESS_KEY_ID", "mmmpm"),
            ("AWS_SECRET_ACCESS_KEY", "mmmpm_dev_password"),
        ]
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .to_vec(),
    };
    let bucket = bucket.unwrap_or_else(|_| "s3://files".to_string());
    // The prefix also checks that files are stored below the path of the URL.
    let storage = Storage::open(&format!("{bucket}/test/storage"), options).unwrap();
    files_are_stored_once(storage).await;
}
