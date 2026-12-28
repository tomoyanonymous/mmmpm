//! Ownership of package names in a registry
//!
//! The owner of a name is a chain of signed records. See ADR-0005.

use crate::crypto::{Digest, PublicKey};
use crate::dsse::{Envelope, EnvelopeError, OpenedEnvelope, Payload};
use crate::name::{validate_package_name, PackageNameError};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Number of keys that a name record may have
pub const MAX_KEYS: usize = 16;

/// Record of the keys that own a package name
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NameRecord {
    pub schema_version: NameRecordVersion,
    /// URL of the registry to which the record belongs
    pub registry: String,
    /// Package name
    pub name: String,
    /// Keys that may publish releases and sign the next record
    pub keys: Vec<PublicKey>,
    /// Digest of the previous record, absent in the first one
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<Digest>,
    /// Set only by the registry operator, after all keys of the previous record were lost
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reset: bool,
    /// Time in the format of RFC 3339. Informative, because the signer can choose it freely.
    pub created_at: String,
}

impl Payload for NameRecord {
    const TYPE: &'static str = "application/vnd.mmmpm.name.v1+json";
}

/// Format of a [`NameRecord`]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NameRecordVersion {
    #[serde(rename = "name/v1")]
    V1,
}

/// Reason why the records of a name are rejected
#[derive(Debug, Error)]
pub enum NameRecordError {
    #[error(transparent)]
    Name(#[from] PackageNameError),
    #[error("'{0}' has no name records")]
    Empty(String),
    #[error("Name record {index} of '{name}' is not valid")]
    Record {
        index: usize,
        name: String,
        source: InvalidRecord,
    },
}

/// Reason why one name record does not continue its chain
#[derive(Debug, Error)]
pub enum InvalidRecord {
    #[error(transparent)]
    Envelope(#[from] EnvelopeError),
    #[error("It belongs to '{name}' in {registry}")]
    OtherName { name: String, registry: String },
    #[error("It does not refer to the record before it")]
    BrokenChain,
    #[error("The first record cannot be a reset")]
    ResetWithoutOwner,
    #[error("It has {0} keys, but at most {MAX_KEYS} are allowed")]
    TooManyKeys(usize),
    #[error("It is not signed by one of its own keys")]
    NotSignedByNewKey,
    #[error("It is not signed by a key of the record before it")]
    NotSignedByPreviousKey,
}

/// Reason why a name no longer belongs to the owner that a project has pinned
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum OwnerChange {
    #[error("The registry reset the owner of '{name}' with the record {record}")]
    Reset { name: String, record: Digest },
    #[error("The records of '{name}' do not contain the pinned owner {pinned}")]
    Unknown { name: String, pinned: Digest },
}

/// Verified chain of the records of one name
#[derive(Debug, Clone)]
pub struct NameHistory {
    name: String,
    records: Vec<(Digest, NameRecord)>,
}

impl NameHistory {
    /// Verify all records of a name, ordered from the first to the latest.
    ///
    /// Only the registry vouches for the first record and for a reset. For a project that has
    /// used the name before, [`NameHistory::check_owner`] detects both.
    pub fn verify(
        registry: &str,
        name: &str,
        envelopes: &[Envelope],
    ) -> Result<Self, NameRecordError> {
        validate_package_name(name)?;
        if envelopes.is_empty() {
            return Err(NameRecordError::Empty(name.to_string()));
        }
        let invalid = |index: usize, source: InvalidRecord| NameRecordError::Record {
            index,
            name: name.to_string(),
            source,
        };
        let signed = envelopes
            .iter()
            .enumerate()
            .map(|(index, envelope)| {
                SignedRecord::read(envelope).map_err(|source| invalid(index, source))
            })
            .collect::<Result<Vec<_>, _>>()?;
        signed.iter().enumerate().try_for_each(|(index, current)| {
            let previous = index
                .checked_sub(1)
                .map(|index| (&signed[index].digest, signed[index].record.keys.as_slice()));
            current
                .check(registry, name, previous)
                .map_err(|source| invalid(index, source))
        })?;
        let records = signed
            .into_iter()
            .map(|signed| (signed.digest, signed.record))
            .collect();
        Ok(Self {
            name: name.to_string(),
            records,
        })
    }

    /// Continue from the latest record of a name without the records before it.
    ///
    /// Only for a registry that verified `latest` when it stored it. Everyone else has to use
    /// [`NameHistory::verify`].
    pub fn from_trusted_latest(name: &str, latest: &Envelope) -> Result<Self, InvalidRecord> {
        let latest = SignedRecord::read(latest)?;
        Ok(Self {
            name: name.to_string(),
            records: vec![(latest.digest, latest.record)],
        })
    }

    /// Check that a new record continues the latest one.
    pub fn check_next(&self, registry: &str, next: &Envelope) -> Result<(), InvalidRecord> {
        let (digest, record) = &self.records[self.records.len() - 1];
        SignedRecord::read(next)?.check(registry, &self.name, Some((digest, &record.keys)))
    }

    /// Package name to which the records belong.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Digest of the latest record, which a project pins as the owner of the name.
    pub fn owner(&self) -> Digest {
        self.records[self.records.len() - 1].0
    }

    /// Keys that a record gives the right to publish.
    pub fn keys(&self, record: &Digest) -> Option<&[PublicKey]> {
        self.position(record)
            .map(|index| self.records[index].1.keys.as_slice())
    }

    /// Check that the name passed only from key to key since a project pinned `pinned`.
    pub fn check_owner(&self, pinned: &Digest) -> Result<(), OwnerChange> {
        let index = self.position(pinned).ok_or_else(|| OwnerChange::Unknown {
            name: self.name.clone(),
            pinned: *pinned,
        })?;
        self.records
            .iter()
            .skip(index + 1)
            .find(|(_, record)| record.reset)
            .map_or(Ok(()), |(digest, _)| {
                Err(OwnerChange::Reset {
                    name: self.name.clone(),
                    record: *digest,
                })
            })
    }

    fn position(&self, record: &Digest) -> Option<usize> {
        self.records.iter().position(|(digest, _)| digest == record)
    }
}

/// Record that is not verified yet, with the envelope from which it was read
struct SignedRecord {
    digest: Digest,
    record: NameRecord,
    envelope: OpenedEnvelope<NameRecord>,
}

impl SignedRecord {
    fn read(envelope: &Envelope) -> Result<Self, InvalidRecord> {
        let envelope = envelope.open::<NameRecord>()?;
        Ok(Self {
            digest: envelope.digest(),
            // The record itself names the keys that have to sign it, so it is read first.
            record: envelope.parse_unverified()?,
            envelope,
        })
    }

    /// Check the record against the digest and the keys of the record before it.
    fn check(
        &self,
        registry: &str,
        name: &str,
        previous: Option<(&Digest, &[PublicKey])>,
    ) -> Result<(), InvalidRecord> {
        let record = &self.record;
        if record.keys.len() > MAX_KEYS {
            return Err(InvalidRecord::TooManyKeys(record.keys.len()));
        }
        if !self.envelope.is_signed_by(&record.keys) {
            return Err(InvalidRecord::NotSignedByNewKey);
        }
        if record.registry != registry || record.name != name {
            return Err(InvalidRecord::OtherName {
                name: record.name.clone(),
                registry: record.registry.clone(),
            });
        }
        if record.previous != previous.map(|(digest, _)| *digest) {
            return Err(InvalidRecord::BrokenChain);
        }
        match previous {
            None if record.reset => Err(InvalidRecord::ResetWithoutOwner),
            Some((_, keys)) if !record.reset && !self.envelope.is_signed_by(keys) => {
                Err(InvalidRecord::NotSignedByPreviousKey)
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;

    const REGISTRY: &str = "https://registry.example.com";
    const NAME: &str = "my-synth";

    fn key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    fn record(keys: &[u8], previous: Option<&Envelope>) -> NameRecord {
        NameRecord {
            schema_version: NameRecordVersion::V1,
            registry: REGISTRY.to_string(),
            name: NAME.to_string(),
            keys: keys
                .iter()
                .map(|seed| PublicKey::from(&key(*seed)))
                .collect(),
            previous: previous.map(|envelope| envelope.open::<NameRecord>().unwrap().digest()),
            reset: false,
            created_at: "2026-12-27T00:00:00Z".to_string(),
        }
    }

    fn sign(record: &NameRecord, signers: &[u8]) -> Envelope {
        let keys: Vec<SigningKey> = signers.iter().map(|seed| key(*seed)).collect();
        Envelope::sign(record, &keys.iter().collect::<Vec<_>>()).unwrap()
    }

    fn verify(envelopes: &[Envelope]) -> Result<NameHistory, NameRecordError> {
        NameHistory::verify(REGISTRY, NAME, envelopes)
    }

    fn rejection(envelopes: &[Envelope]) -> InvalidRecord {
        match verify(envelopes) {
            Err(NameRecordError::Record { source, .. }) => source,
            other => panic!("{other:?}"),
        }
    }

    /// The envelope was made with the Python package `cryptography`. Ed25519 signatures are
    /// deterministic, so signing the same record has to give the same envelope.
    #[test]
    fn envelope_of_another_implementation_matches() {
        let envelope: Envelope =
            serde_json::from_str(include_str!("../tests/data/name_record_envelope.json")).unwrap();
        assert!(verify(std::slice::from_ref(&envelope)).is_ok());
        assert_eq!(sign(&record(&[1], None), &[1]), envelope);
    }

    #[test]
    fn owner_can_rotate_keys() {
        let first = sign(&record(&[1], None), &[1]);
        let second = sign(&record(&[2], Some(&first)), &[1, 2]);
        let third = sign(&record(&[2, 3], Some(&second)), &[2]);
        let pinned = verify(std::slice::from_ref(&first)).unwrap().owner();

        let history = verify(&[first, second, third]).unwrap();
        assert_eq!(history.check_owner(&pinned), Ok(()));
        assert_eq!(history.check_owner(&history.owner()), Ok(()));
        // A release under an older record stays valid after a rotation.
        assert_eq!(history.keys(&pinned), Some(&[PublicKey::from(&key(1))][..]));
    }

    #[test]
    fn next_record_is_checked_against_the_latest_one() {
        let first = sign(&record(&[1], None), &[1]);
        let second = sign(&record(&[2], Some(&first)), &[1, 2]);
        let latest = NameHistory::from_trusted_latest(NAME, &second).unwrap();
        let next = record(&[3], Some(&second));
        assert!(latest.check_next(REGISTRY, &sign(&next, &[2, 3])).is_ok());
        assert!(matches!(
            latest.check_next(REGISTRY, &sign(&next, &[1, 3])),
            Err(InvalidRecord::NotSignedByPreviousKey)
        ));
        let fork = sign(&record(&[3], Some(&first)), &[2, 3]);
        assert!(matches!(
            latest.check_next(REGISTRY, &fork),
            Err(InvalidRecord::BrokenChain)
        ));
    }

    #[test]
    fn rotation_needs_the_old_and_the_new_key() {
        let first = sign(&record(&[1], None), &[1]);
        let next = record(&[2], Some(&first));
        assert!(matches!(
            rejection(&[first.clone(), sign(&next, &[2])]),
            InvalidRecord::NotSignedByPreviousKey
        ));
        assert!(matches!(
            rejection(&[first, sign(&next, &[1])]),
            InvalidRecord::NotSignedByNewKey
        ));
    }

    #[test]
    fn number_of_keys_is_limited() {
        assert!(verify(&[sign(&record(&[1; MAX_KEYS], None), &[1])]).is_ok());
        assert!(matches!(
            rejection(&[sign(&record(&[1; MAX_KEYS + 1], None), &[1])]),
            InvalidRecord::TooManyKeys(_)
        ));
    }

    #[test]
    fn first_record_is_signed_by_its_own_key() {
        assert!(matches!(
            rejection(&[sign(&record(&[1], None), &[2])]),
            InvalidRecord::NotSignedByNewKey
        ));
        assert!(matches!(
            rejection(&[sign(&record(&[], None), &[1])]),
            InvalidRecord::NotSignedByNewKey
        ));
        let reset = NameRecord {
            reset: true,
            ..record(&[1], None)
        };
        assert!(matches!(
            rejection(&[sign(&reset, &[1])]),
            InvalidRecord::ResetWithoutOwner
        ));
        assert!(matches!(verify(&[]), Err(NameRecordError::Empty(_))));
    }

    #[test]
    fn records_of_other_names_and_gaps_are_rejected() {
        let first = sign(&record(&[1], None), &[1]);
        let other_name = NameRecord {
            name: "other".to_string(),
            ..record(&[1], None)
        };
        let other_registry = NameRecord {
            registry: "https://mirror.example.com".to_string(),
            ..record(&[1], None)
        };
        [other_name, other_registry].iter().for_each(|other| {
            assert!(matches!(
                rejection(&[sign(other, &[1])]),
                InvalidRecord::OtherName { .. }
            ));
        });

        let second = sign(&record(&[2], Some(&first)), &[1, 2]);
        let third = sign(&record(&[2], Some(&second)), &[2]);
        [vec![second.clone()], vec![first, third]]
            .iter()
            .for_each(|chain| assert!(matches!(rejection(chain), InvalidRecord::BrokenChain)));
    }

    #[test]
    fn reset_and_replacement_are_reported_to_projects_with_a_pin() {
        let first = sign(&record(&[1], None), &[1]);
        let pinned = verify(std::slice::from_ref(&first)).unwrap().owner();
        let reset = NameRecord {
            reset: true,
            ..record(&[2], Some(&first))
        };
        let history = verify(&[first, sign(&reset, &[2])]).unwrap();
        assert_eq!(
            history.check_owner(&pinned),
            Err(OwnerChange::Reset {
                name: NAME.to_string(),
                record: history.owner()
            })
        );
        // After the user accepted the new owner, its record is the pinned one.
        assert_eq!(history.check_owner(&history.owner()), Ok(()));

        let replaced = verify(&[sign(&record(&[2], None), &[2])]).unwrap();
        assert!(matches!(
            replaced.check_owner(&pinned),
            Err(OwnerChange::Unknown { .. })
        ));
    }

    #[test]
    fn unknown_fields_and_versions_are_rejected() {
        let valid = serde_json::to_string(&record(&[1], None)).unwrap();
        assert!(serde_json::from_str::<NameRecord>(&valid).is_ok());
        [
            valid.replace("name/v1", "name/v2"),
            valid.replace("\"created_at\"", "\"threshold\":2,\"created_at\""),
        ]
        .iter()
        .for_each(|json| assert!(serde_json::from_str::<NameRecord>(json).is_err(), "{json}"));
    }
}
