//! Reasons why the registry refuses a request

use crate::storage::StorageError;
use mmmpm_common::api::LimitError;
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
    #[error("'{name}' has no version {version}")]
    UnknownVersion { name: String, version: Version },
    #[error("The operator of the registry removed version {version} of '{name}': {reason}")]
    Removed {
        name: String,
        version: String,
        reason: String,
    },
    #[error("The operator of the registry blocked the name '{name}': {reason}")]
    Blocked { name: String, reason: String },
    #[error("The statement does not refer to the latest yank statement about the release")]
    YankNotLatest,
    #[error("The yank statement is not valid")]
    Yank(#[source] EnvelopeError),
    #[error("The record is not a request to reset the owner of a name")]
    NoReset,
    #[error(
        "Nobody confirmed the key {key} in the browser yet. 'mmmpm publish' shows the address"
    )]
    KeyNotConfirmed { key: String },
    #[error("The owner of the key {key} has to agree to the policy of the registry in the browser. 'mmmpm publish' shows the address")]
    PolicyNotAgreed { key: String },
    #[error("This address is not valid, or the policy has changed. Run 'mmmpm publish' again to get a new one")]
    ConfirmationLink,
    #[error("Failed to check the confirmation")]
    Confirmation(#[source] reqwest::Error),
    #[error("The check in the browser does not work now. Try again later")]
    Turnstile(String),
    #[error("The upload stopped or was too slow")]
    TooSlow,
    #[error("Too many requests. Try again in {0} seconds")]
    RateLimited(u64),
    #[error("The registry receives another release of this package, or too many others. Try again later")]
    TooManyUploads,
    #[error("The registry accepts nothing new for now: {0}")]
    Paused(String),
    #[error("All versions of '{name}' together can have at most {limit} bytes")]
    PackageFull { name: String, limit: u64 },
    #[error("The registry has no space for more files")]
    RegistryFull,
    #[error("There is no file {0}")]
    UnknownFile(Digest),
    #[error(transparent)]
    TooLarge(#[from] LimitError),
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
