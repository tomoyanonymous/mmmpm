//! Rows of the database tables, see the `migration` crate

pub mod agreement;
pub mod confirmed_key;
pub mod name_record;
pub mod pause;
pub mod policy;
pub mod release;
pub mod release_file;
pub mod work;
pub mod yank;

use mmmpm_common::dsse::{Envelope, EnvelopeSignature, Payload};
use sea_orm::FromJsonQueryResult;
use serde::{Deserialize, Serialize};

/// Signatures of an envelope in a JSON column
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromJsonQueryResult)]
pub struct Signatures(pub Vec<EnvelopeSignature>);

impl Signatures {
    /// Envelope with the stored bytes of a payload.
    pub fn envelope<P: Payload>(self, payload: &[u8]) -> Envelope {
        Envelope::from_parts::<P>(payload, self.0)
    }
}
