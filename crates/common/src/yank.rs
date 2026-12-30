//! Statements of the owner that a release should not be used any more
//!
//! See ADR-0008.

use crate::crypto::Digest;
use crate::dsse::Payload;
use serde::{Deserialize, Serialize};

/// Withdraws a release, or allows it again
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Yank {
    pub schema_version: YankVersion,
    /// Package name
    pub name: String,
    /// Latest name record, whose keys can sign the statement. It also determines the registry.
    pub name_record: Digest,
    /// Release that is withdrawn
    pub release: Digest,
    /// `false` allows the release again.
    pub yanked: bool,
    /// Statement about the same release before this one. Nobody can therefore send an old
    /// statement again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<Digest>,
    /// Time in the format of RFC 3339
    pub created_at: String,
}

impl Payload for Yank {
    const TYPE: &'static str = "application/vnd.mmmpm.yank.v1+json";
}

/// Format version of a yank statement
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum YankVersion {
    #[serde(rename = "yank/v1")]
    V1,
}
