//! Signed payloads in DSSE envelopes
//!
//! See ADR-0001 and <https://github.com/secure-systems-lab/dsse>.

use crate::crypto::{Digest, PublicKey};
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig, STANDARD};
use base64::engine::DecodePaddingMode;
use base64::{alphabet, Engine};
use ed25519_dalek::{Signer, SigningKey};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::marker::PhantomData;
use thiserror::Error;

/// Data that is signed as JSON
pub trait Payload: Serialize + DeserializeOwned {
    /// Media type that separates this kind of payload from all others
    const TYPE: &'static str;
}

/// Number of signatures that an envelope may have. Every signature is checked with every accepted
/// key, so a limit keeps the work for a hostile envelope small.
pub const MAX_SIGNATURES: usize = 16;

/// Reason why an envelope is rejected
#[derive(Debug, Error)]
pub enum EnvelopeError {
    #[error("The envelope is not valid base64")]
    Base64(#[from] base64::DecodeError),
    #[error("Expected a payload of type '{expected}', found '{found}'")]
    PayloadType {
        expected: &'static str,
        found: String,
    },
    #[error("The envelope has {0} signatures, but at most {MAX_SIGNATURES} are allowed")]
    TooManySignatures(usize),
    #[error("No signature by an accepted key")]
    NotSigned,
    #[error("Failed to read the payload")]
    Parse(#[source] serde_json::Error),
    #[error("Failed to write the payload")]
    Serialize(#[source] serde_json::Error),
}

/// JSON envelope with a payload and its signatures, as it is transmitted
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Envelope {
    /// Base64 of the signed bytes
    pub payload: String,
    pub payload_type: String,
    pub signatures: Vec<EnvelopeSignature>,
}

/// Signature in an [`Envelope`]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvelopeSignature {
    /// Hint for finding the key. It is not authenticated, so verification ignores it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub keyid: String,
    /// Base64 of the signature
    pub sig: String,
}

impl Envelope {
    /// Put the exact bytes of a payload and its signatures back into an envelope.
    pub fn from_parts<P: Payload>(payload: &[u8], signatures: Vec<EnvelopeSignature>) -> Self {
        Self {
            payload: STANDARD.encode(payload),
            payload_type: P::TYPE.to_string(),
            signatures,
        }
    }

    /// Sign a payload with every key.
    pub fn sign<P: Payload>(payload: &P, keys: &[&SigningKey]) -> Result<Self, EnvelopeError> {
        let bytes = serde_json::to_vec(payload).map_err(EnvelopeError::Serialize)?;
        let message = pre_authentication_encoding(P::TYPE, &bytes);
        Ok(Self {
            payload: STANDARD.encode(&bytes),
            payload_type: P::TYPE.to_string(),
            signatures: keys
                .iter()
                .map(|key| EnvelopeSignature {
                    keyid: PublicKey::from(*key).to_string(),
                    sig: STANDARD.encode(key.sign(&message).to_bytes()),
                })
                .collect(),
        })
    }

    /// Decode the bytes of the payload and the signatures.
    pub fn open<P: Payload>(&self) -> Result<OpenedEnvelope<P>, EnvelopeError> {
        if self.payload_type != P::TYPE {
            return Err(EnvelopeError::PayloadType {
                expected: P::TYPE,
                found: self.payload_type.clone(),
            });
        }
        if self.signatures.len() > MAX_SIGNATURES {
            return Err(EnvelopeError::TooManySignatures(self.signatures.len()));
        }
        let payload = decode_base64(&self.payload)?;
        Ok(OpenedEnvelope {
            message: pre_authentication_encoding(P::TYPE, &payload),
            payload,
            signatures: self
                .signatures
                .iter()
                .map(|signature| decode_base64(&signature.sig))
                .collect::<Result<_, _>>()?,
            payload_type: PhantomData,
        })
    }
}

/// Decoded envelope whose signatures are not verified yet
///
/// It can only be read as the type with which it was opened, because the signatures cover that type:
///
/// ```compile_fail,E0308
/// use mmmpm_common::dsse::{Envelope, EnvelopeError, Payload};
///
/// fn confuse<A: Payload, B: Payload>(envelope: &Envelope) -> Result<B, EnvelopeError> {
///     envelope.open::<A>()?.verify(&[])
/// }
/// ```
#[derive(Debug)]
pub struct OpenedEnvelope<P> {
    payload: Vec<u8>,
    message: Vec<u8>,
    signatures: Vec<Vec<u8>>,
    payload_type: PhantomData<P>,
}

impl<P: Payload> OpenedEnvelope<P> {
    /// Digest that identifies the payload, independent of its signatures.
    pub fn digest(&self) -> Digest {
        Digest::of(&self.payload)
    }

    /// Exact bytes that are signed.
    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    /// Whether at least one of `keys` signed the payload.
    pub fn is_signed_by(&self, keys: &[PublicKey]) -> bool {
        self.signer(keys).is_some()
    }

    /// The first of `keys` that signed the payload.
    pub fn signer(&self, keys: &[PublicKey]) -> Option<PublicKey> {
        keys.iter()
            .find(|key| {
                self.signatures
                    .iter()
                    .any(|signature| key.verifies(&self.message, signature))
            })
            .copied()
    }

    /// Read the payload after checking that one of `keys` signed it.
    pub fn verify(&self, keys: &[PublicKey]) -> Result<P, EnvelopeError> {
        if self.is_signed_by(keys) {
            self.parse_unverified()
        } else {
            Err(EnvelopeError::NotSigned)
        }
    }

    /// Read the payload without a check.
    ///
    /// Use the result only to find the keys that have to sign the payload, and then verify it.
    pub fn parse_unverified(&self) -> Result<P, EnvelopeError> {
        serde_json::from_slice(&self.payload).map_err(EnvelopeError::Parse)
    }
}

/// Bytes that are signed. They include the type and all lengths, so that they have one reading.
fn pre_authentication_encoding(payload_type: &str, payload: &[u8]) -> Vec<u8> {
    let header = format!(
        "DSSEv1 {} {payload_type} {} ",
        payload_type.len(),
        payload.len()
    );
    [header.as_bytes(), payload].concat()
}

/// Decode standard or URL-safe base64. DSSE requires verifiers to accept both.
fn decode_base64(text: &str) -> Result<Vec<u8>, base64::DecodeError> {
    let alphabet = if text.contains(['-', '_']) {
        &alphabet::URL_SAFE
    } else {
        &alphabet::STANDARD
    };
    let config =
        GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent);
    GeneralPurpose::new(alphabet, config).decode(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Note {
        text: String,
    }

    impl Payload for Note {
        const TYPE: &'static str = "application/vnd.mmmpm.test-note.v1+json";
    }

    #[derive(Debug, Serialize, Deserialize)]
    struct Order {
        text: String,
    }

    impl Payload for Order {
        const TYPE: &'static str = "application/vnd.mmmpm.test-order.v1+json";
    }

    fn key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    fn note() -> Note {
        Note {
            text: "音楽?>".to_string(),
        }
    }

    #[test]
    fn encoding_matches_the_dsse_test_vector() {
        assert_eq!(
            pre_authentication_encoding("http://example.com/HelloWorld", b"hello world"),
            b"DSSEv1 29 http://example.com/HelloWorld 11 hello world"
        );
    }

    #[test]
    fn only_a_signing_key_verifies() {
        let envelope = Envelope::sign(&note(), &[&key(1), &key(2)]).unwrap();
        let json = serde_json::to_string(&envelope).unwrap();
        let opened = serde_json::from_str::<Envelope>(&json)
            .unwrap()
            .open::<Note>()
            .unwrap();
        [1, 2].iter().for_each(|seed| {
            let accepted = [PublicKey::from(&key(*seed))];
            assert_eq!(opened.verify(&accepted).unwrap(), note());
        });
        assert!(matches!(
            opened.verify(&[PublicKey::from(&key(3))]),
            Err(EnvelopeError::NotSigned)
        ));
        assert!(!opened.is_signed_by(&[]));
    }

    #[test]
    fn changed_payload_or_type_is_rejected() {
        let accepted = [PublicKey::from(&key(1))];
        let envelope = Envelope::sign(&note(), &[&key(1)]).unwrap();

        let changed = Envelope {
            payload: STANDARD.encode(br#"{"text":"other"}"#),
            ..envelope.clone()
        };
        assert!(!changed.open::<Note>().unwrap().is_signed_by(&accepted));

        assert!(matches!(
            envelope.open::<Order>(),
            Err(EnvelopeError::PayloadType { .. })
        ));
        let relabelled = Envelope {
            payload_type: Order::TYPE.to_string(),
            ..envelope
        };
        assert!(!relabelled.open::<Order>().unwrap().is_signed_by(&accepted));
    }

    #[test]
    fn envelope_is_restored_from_its_parts() {
        let envelope = Envelope::sign(&note(), &[&key(1)]).unwrap();
        let opened = envelope.open::<Note>().unwrap();
        let restored = Envelope::from_parts::<Note>(opened.payload(), envelope.signatures.clone());
        assert_eq!(restored, envelope);
    }

    #[test]
    fn number_of_signatures_is_limited() {
        let envelope = Envelope::sign(&note(), &[&key(1)]).unwrap();
        let with_signatures = |count: usize| Envelope {
            signatures: vec![envelope.signatures[0].clone(); count],
            ..envelope.clone()
        };
        assert!(with_signatures(MAX_SIGNATURES).open::<Note>().is_ok());
        assert!(matches!(
            with_signatures(MAX_SIGNATURES + 1).open::<Note>(),
            Err(EnvelopeError::TooManySignatures(_))
        ));
    }

    #[test]
    fn url_safe_base64_is_accepted() {
        let envelope = Envelope::sign(&note(), &[&key(1)]).unwrap();
        let url_safe = |text: &str| text.replace('+', "-").replace('/', "_").replace('=', "");
        let converted = Envelope {
            payload: url_safe(&envelope.payload),
            signatures: envelope
                .signatures
                .iter()
                .map(|signature| EnvelopeSignature {
                    keyid: String::new(),
                    sig: url_safe(&signature.sig),
                })
                .collect(),
            ..envelope
        };
        let opened = converted.open::<Note>().unwrap();
        assert!(opened.is_signed_by(&[PublicKey::from(&key(1))]));
    }
}
