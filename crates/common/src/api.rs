//! Answers of the registry API

use crate::crypto::Digest;
use crate::release::{Artifact, ArtifactKind};
use semver::Version;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Size limit of an envelope in bytes
pub const MAX_ENVELOPE_SIZE: usize = 256 * 1024;

/// Answer to a published name record or release
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Published {
    /// Digest under which the registry keeps the payload
    pub digest: Digest,
}

/// Package name with its releases
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Work {
    pub name: String,
    /// Digest of the latest name record
    pub owner: Digest,
    /// Releases from the lowest to the highest version
    pub releases: Vec<ReleaseSummary>,
}

/// Release in the list of a [`Work`]
///
/// The registry does not sign this list. Clients have to verify the release itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseSummary {
    pub version: Version,
    pub digest: Digest,
    /// Time when the registry received the release, in the format of RFC 3339
    pub created_at: String,
    pub yanked: bool,
    /// Digest of the latest yank statement, to which the next one has to refer
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_yank: Option<Digest>,
}

/// What is missing before a key can publish
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyStatus {
    /// Whether the key can register names
    pub confirmed: bool,
    /// Whether its owner agreed to the policy of the registry
    pub agreed: bool,
    /// Digest of the current text of the policy, if there is one
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<Digest>,
}

/// Size limits of the files of a release in bytes, which the operator of a registry chooses
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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

/// Reason why the files of a release are too large
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LimitError {
    #[error("The package archive can have at most {0} bytes. Large files such as recordings have to be assets")]
    Package(u64),
    #[error("The files of a release can have at most {0} bytes together")]
    Release(u64),
}

impl Limits {
    /// Compare the sizes in a release with the limits.
    pub fn check(&self, artifacts: &[Artifact]) -> Result<(), LimitError> {
        let total = artifacts.iter().fold(0, |total: u64, artifact| {
            total.saturating_add(artifact.size)
        });
        let package_too_large = artifacts
            .iter()
            .any(|artifact| artifact.kind == ArtifactKind::Package && artifact.size > self.package);
        if package_too_large {
            Err(LimitError::Package(self.package))
        } else if total > self.release {
            Err(LimitError::Release(self.release))
        } else {
            Ok(())
        }
    }
}

/// Answer to a request that failed
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    /// Identifier of the kind of error, for programs
    pub code: String,
    /// Explanation for people
    pub message: String,
}
