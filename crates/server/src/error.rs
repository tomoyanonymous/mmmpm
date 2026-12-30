//! Reasons why the registry refuses a request

use crate::storage::StorageError;
use mmmpm_common::crypto::{Digest, ParseCryptoError};
use mmmpm_common::dsse::EnvelopeError;
use mmmpm_common::name_record::{InvalidRecord, NameRecordError};
use mmmpm_common::release::ReleaseError;
use mmmpm_common::PackageNameError;
use sea_orm::DbErr;
use semver::Version;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum RegistryError {
    #[error("The request is not valid: {0}")]
    Request(String),
    #[error(transparent)]
    Envelope(#[from] EnvelopeError),
    #[error(transparent)]
    Name(#[from] PackageNameError),
    #[error("{}", with_sources(.0))]
    NameRecord(#[from] NameRecordError),
    #[error("{}", with_sources(.0))]
    NextNameRecord(#[from] InvalidRecord),
    #[error("{}", with_sources(.0))]
    Release(#[from] ReleaseError),
    #[error("'{0}' is not a time in the format of RFC 3339")]
    CreatedAt(String),
    #[error("The release depends on '{0}', which is not registered here")]
    UnknownDependency(String),
    #[error("Only the operator of the registry can reset the owner of a name")]
    ResetForbidden,
    #[error("The name '{0}' already has an owner")]
    NameTaken(String),
    #[error("'{requested}' is the same mimium module as '{existing}', which already has an owner")]
    ModuleTaken { requested: String, existing: String },
    #[error("The record does not refer to the latest record {latest} of '{name}'")]
    RecordNotLatest { name: String, latest: Digest },
    #[error("The release does not refer to the latest name record {latest} of '{name}'")]
    OwnerNotLatest { name: String, latest: Digest },
    #[error("Version {existing} of '{name}' already exists")]
    VersionExists { name: String, existing: Version },
    #[error("'{0}' is not registered here")]
    UnknownName(String),
    #[error("There is no release {0}")]
    UnknownRelease(Digest),
    #[error("There is no file {0}")]
    UnknownFile(Digest),
    #[error("The package archive can have at most {0} bytes. Large files such as recordings have to be assets")]
    PackageTooLarge(u64),
    #[error("The files of a release can have at most {0} bytes together")]
    ReleaseTooLarge(u64),
    #[error("The file {0} of the release is missing")]
    MissingArtifact(Digest),
    #[error("The part '{0}' is not a file of the release, or is repeated")]
    UnexpectedPart(String),
    #[error("The content of the file {0} does not have the signed digest and size")]
    ArtifactMismatch(Digest),
    #[error("Failed to write a temporary file")]
    TemporaryFile(#[source] std::io::Error),
    #[error("The storage failed")]
    Storage(#[from] StorageError),
    #[error("The database failed")]
    Database(#[from] DbErr),
    #[error("The database contains no name record of '{0}'")]
    NoStoredRecord(String),
    #[error("The database contains an invalid digest")]
    StoredDigest(#[source] ParseCryptoError),
    #[error("The database contains an invalid version")]
    StoredVersion(#[source] semver::Error),
    #[error("The database contains an invalid name record")]
    StoredRecord(#[source] InvalidRecord),
}

/// Message of an error followed by its causes, for errors that name only their own part.
pub fn with_sources(error: &dyn std::error::Error) -> String {
    std::iter::successors(Some(error), |error| error.source())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}
