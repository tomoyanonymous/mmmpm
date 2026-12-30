//! Public keys and digests in the form used in signed payloads

use ed25519_dalek::{Signature, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::fmt;
use std::str::FromStr;
use thiserror::Error;

const KEY_PREFIX: &str = "ed25519:";
const DIGEST_PREFIX: &str = "sha256:";
/// Length of a public key and of a digest
const BYTES: usize = 32;

/// Reason why a public key or a digest cannot be read
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ParseCryptoError {
    #[error("Expected '{expected}' followed by 64 lowercase hexadecimal digits, found '{found}'")]
    Format {
        expected: &'static str,
        found: String,
    },
    #[error("'{0}' is not an Ed25519 public key")]
    InvalidKey(String),
}

/// Ed25519 public key, written as `ed25519:<hex>`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PublicKey(VerifyingKey);

impl PublicKey {
    /// Check a signature. Weak keys, for which one signature fits several messages, never match.
    pub fn verifies(&self, message: &[u8], signature: &[u8]) -> bool {
        Signature::from_slice(signature)
            .is_ok_and(|signature| self.0.verify_strict(message, &signature).is_ok())
    }
}

impl From<VerifyingKey> for PublicKey {
    fn from(key: VerifyingKey) -> Self {
        Self(key)
    }
}

impl From<&SigningKey> for PublicKey {
    fn from(key: &SigningKey) -> Self {
        Self(key.verifying_key())
    }
}

impl fmt::Display for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{KEY_PREFIX}{}", hex::encode(self.0.as_bytes()))
    }
}

impl FromStr for PublicKey {
    type Err = ParseCryptoError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        VerifyingKey::from_bytes(&parse_bytes(KEY_PREFIX, text)?)
            .map(Self)
            .map_err(|_| ParseCryptoError::InvalidKey(text.to_string()))
    }
}

/// SHA-256 digest, written as `sha256:<hex>`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Digest([u8; BYTES]);

impl Digest {
    /// Digest of `bytes`.
    pub fn of(bytes: &[u8]) -> Self {
        Self(<Sha256 as sha2::Digest>::digest(bytes).into())
    }

    /// Hexadecimal digits without the prefix, for file names.
    pub fn hex(&self) -> String {
        hex::encode(self.0)
    }
}

/// Digest of data that arrives in parts
#[derive(Debug, Clone, Default)]
pub struct DigestBuilder(Sha256);

impl DigestBuilder {
    /// Add the next part.
    pub fn update(&mut self, bytes: &[u8]) {
        sha2::Digest::update(&mut self.0, bytes);
    }

    /// Digest of all parts together.
    pub fn finish(self) -> Digest {
        Digest(sha2::Digest::finalize(self.0).into())
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{DIGEST_PREFIX}{}", self.hex())
    }
}

impl FromStr for Digest {
    type Err = ParseCryptoError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        parse_bytes(DIGEST_PREFIX, text).map(Self)
    }
}

/// Read prefixed hexadecimal digits. Only lowercase is accepted, so that a value has one spelling.
fn parse_bytes(expected: &'static str, text: &str) -> Result<[u8; BYTES], ParseCryptoError> {
    text.strip_prefix(expected)
        .filter(|digits| !digits.contains(|c: char| c.is_ascii_uppercase()))
        .and_then(|digits| hex::decode(digits).ok())
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| ParseCryptoError::Format {
            expected,
            found: text.to_string(),
        })
}

macro_rules! convert_as_string {
    ($($type:ty),*) => {$(
        impl TryFrom<String> for $type {
            type Error = ParseCryptoError;

            fn try_from(text: String) -> Result<Self, Self::Error> {
                text.parse()
            }
        }

        impl From<$type> for String {
            fn from(value: $type) -> Self {
                value.to_string()
            }
        }
    )*};
}

convert_as_string!(PublicKey, Digest);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_has_one_spelling() {
        // Test vector of FIPS 180-2 for "abc"
        let text = "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(Digest::of(b"abc").to_string(), text);
        assert_eq!(text.parse(), Ok(Digest::of(b"abc")));
        [
            text.replace("ba78", "BA78"),
            text.replace("sha256:", ""),
            text[..text.len() - 2].to_string(),
        ]
        .iter()
        .for_each(|text| assert!(text.parse::<Digest>().is_err(), "{text}"));
    }

    #[test]
    fn weak_key_verifies_nothing() {
        // The identity point: with a lenient check, one signature fits every message.
        let weak: PublicKey = format!("ed25519:01{}", "00".repeat(31)).parse().unwrap();
        let signature = [&[1][..], &[0; 63]].concat();
        assert!(!weak.verifies(b"message", &signature));
    }
}
