//! Answers of the registry API

use crate::crypto::Digest;
use semver::Version;
use serde::{Deserialize, Serialize};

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
}

/// Answer to a request that failed
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    /// Identifier of the kind of error, for programs
    pub code: String,
    /// Explanation for people
    pub message: String,
}
