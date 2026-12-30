//! Request of an author to confirm a key in the browser
//!
//! See ADR-0009 and ADR-0010.

use crate::crypto::{Digest, PublicKey};
use crate::dsse::{Envelope, EnvelopeError, EnvelopeSignature, Payload};
use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};

/// Shows that the owner of a key wants to confirm it, and to agree to a policy
///
/// Only the signature is transmitted, because the registry knows everything else.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmationRequest {
    pub schema_version: ConfirmationVersion,
    /// URL of the registry
    pub registry: String,
    pub key: PublicKey,
    /// Digest of the current text of the policy, if the registry has one. The signature is
    /// therefore not valid for another text.
    pub policy: Option<Digest>,
}

impl Payload for ConfirmationRequest {
    const TYPE: &'static str = "application/vnd.mmmpm.confirmation-request.v1+json";
}

/// Format version of a request for a confirmation
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConfirmationVersion {
    #[serde(rename = "confirmation-request/v1")]
    V1,
}

impl ConfirmationRequest {
    pub fn new(registry: impl Into<String>, key: PublicKey, policy: Option<Digest>) -> Self {
        Self {
            schema_version: ConfirmationVersion::V1,
            registry: registry.into(),
            key,
            policy,
        }
    }

    /// Signature as text that can be a part of a URL
    pub fn sign(&self, key: &SigningKey) -> Result<String, EnvelopeError> {
        Ok(Envelope::sign(self, &[key])?
            .signatures
            .into_iter()
            .map(|signature| signature.sig.replace('+', "-").replace('/', "_"))
            .collect::<String>()
            .trim_end_matches('=')
            .to_string())
    }

    /// Check that the owner of the key signed this request.
    pub fn verify(&self, signature: &str) -> Result<(), EnvelopeError> {
        let payload = serde_json::to_vec(self).map_err(EnvelopeError::Serialize)?;
        let signature = EnvelopeSignature {
            keyid: String::new(),
            sig: signature.to_string(),
        };
        Envelope::from_parts::<Self>(&payload, vec![signature])
            .open::<Self>()?
            .verify(&[self.key])
            .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_is_valid_for_one_request() {
        // Several keys, so that the signatures have all characters of base64.
        (0..50).for_each(|seed| {
            let key = SigningKey::from_bytes(&[seed; 32]);
            let public = PublicKey::from(&key);
            let request = |registry: &str, policy: &[u8]| {
                ConfirmationRequest::new(registry, public, Some(Digest::of(policy)))
            };
            let signature = request("https://a", b"1").sign(&key).unwrap();
            assert!(signature
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c)));
            assert!(request("https://a", b"1").verify(&signature).is_ok());
            assert!(request("https://b", b"1").verify(&signature).is_err());
            assert!(request("https://a", b"2").verify(&signature).is_err());
            let other = PublicKey::from(&SigningKey::from_bytes(&[seed + 1; 32]));
            let other = ConfirmationRequest::new("https://a", other, Some(Digest::of(b"1")));
            assert!(other.verify(&signature).is_err());
        });
    }
}
