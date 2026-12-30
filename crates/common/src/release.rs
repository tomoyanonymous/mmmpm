//! Published versions of packages

use crate::crypto::Digest;
use crate::dsse::{Envelope, EnvelopeError, Payload};
use crate::name::{module_name, validate_package_name, PackageNameError};
use crate::name_record::NameHistory;
use crate::path::{validate_package_paths, PackagePathError};
use crate::types::AiUse;
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use thiserror::Error;

/// Number of characters that the version of a release may have, with all its parts
pub const MAX_VERSION_LENGTH: usize = 128;

/// Version of a package, signed by its author
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub schema_version: ReleaseVersion,
    /// Package name
    pub name: String,
    /// Digest of the name record whose key signs the release. It also determines the registry.
    pub name_record: Digest,
    pub version: Version,
    /// Time in the format of RFC 3339. Informative, because the signer can choose it freely.
    pub created_at: String,
    /// Versions of mimium with which the package works
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mimium_req: Option<VersionReq>,
    pub dependencies: Vec<ReleaseDependency>,
    pub artifacts: Vec<Artifact>,
    pub metadata: ReleaseMetadata,
}

impl Release {
    /// Check everything that does not depend on the owner of the name, and return the archive.
    pub fn check_content(&self) -> Result<&Artifact, ReleaseError> {
        let version_length = self.version.to_string().len();
        if version_length > MAX_VERSION_LENGTH {
            return Err(ReleaseError::VersionTooLong(version_length));
        }
        check_authors(&self.metadata.authors)?;
        check_ai_use(self.metadata.ai.as_ref())?;
        check_dependencies(self)?;
        check_artifacts(&self.artifacts)?;
        package_archive(&self.artifacts)
    }
}

impl Payload for Release {
    const TYPE: &'static str = "application/vnd.mmmpm.release.v1+json";
}

/// Format of a [`Release`]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReleaseVersion {
    #[serde(rename = "release/v1")]
    V1,
}

/// Dependency on another package in the same registry
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseDependency {
    pub name: String,
    pub version_req: VersionReq,
}

/// File that belongs to a release
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub kind: ArtifactKind,
    pub digest: Digest,
    /// Size in bytes
    pub size: u64,
    pub media_type: String,
    /// Place of an asset in the package, with `/` as separator. Only for assets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Rust target triple of the system on which a plugin runs. Only for plugins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// Identifier of the ABI of a plugin, as defined by mimium. Only for plugins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abi: Option<String>,
}

/// Purpose of an [`Artifact`]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArtifactKind {
    /// Archive of the package. Every release has exactly one.
    Package,
    /// Additional file, such as a recording
    Asset,
    /// Native plugin for one system. See ADR-0007.
    Plugin,
}

/// Description for people. Unknown fields are ignored, so that later versions can add some.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Names of the people and generative models that made the package. The order has no meaning.
    pub authors: Vec<String>,
    pub license: String,
    /// License of the samples, if it differs from `license`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub samples_license: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Use of generative AI, if the authors declare it
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai: Option<AiUse>,
}

/// Reason why a release is rejected
#[derive(Debug, Error)]
pub enum ReleaseError {
    #[error(transparent)]
    Envelope(#[from] EnvelopeError),
    #[error("The release belongs to '{found}', not to '{expected}'")]
    OtherName { expected: String, found: String },
    #[error("The records of '{name}' do not contain the name record {record} of the release")]
    UnknownNameRecord { name: String, record: Digest },
    #[error("The release has the digest {found} instead of {expected}")]
    OtherDigest { expected: Digest, found: Digest },
    #[error("The version has {0} characters, but at most {MAX_VERSION_LENGTH} are allowed")]
    VersionTooLong(usize),
    #[error(
        "'authors' needs at least one name. A name cannot be empty or contain control characters"
    )]
    AuthorNames,
    #[error("The name of a model in '[ai]' cannot be empty or contain control characters")]
    AiModelName,
    #[error("A dependency of the release has an invalid name")]
    DependencyName(#[from] PackageNameError),
    #[error("The release depends more than once on the mimium module '{0}'")]
    DuplicateDependency(String),
    #[error(
        "The release depends on '{0}', which has the same mimium module as the release itself"
    )]
    OwnModule(String),
    #[error("The fields 'path', 'target' and 'abi' of the artifact {0} do not fit its kind")]
    ArtifactFields(Digest),
    #[error("An asset of the release has an invalid path")]
    AssetPath(#[from] PackagePathError),
    #[error("The release has two plugins for {target} with the ABI '{abi}'")]
    DuplicatePlugin { target: String, abi: String },
    #[error("The release has {0} package archives instead of one")]
    PackageArchives(usize),
}

/// Release whose signature and content are verified
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedRelease {
    digest: Digest,
    release: Release,
    package: Artifact,
}

impl VerifiedRelease {
    /// Verify a release against the owners of its name.
    ///
    /// This accepts releases of earlier owners, because they stay valid after a rotation. A
    /// registry that receives a new release also has to compare its record with
    /// [`NameHistory::owner`].
    pub fn verify(envelope: &Envelope, history: &NameHistory) -> Result<Self, ReleaseError> {
        let opened = envelope.open::<Release>()?;
        // The release names the record with the keys that have to sign it, so it is read first.
        let claimed = opened.parse_unverified()?;
        if claimed.name != history.name() {
            return Err(ReleaseError::OtherName {
                expected: history.name().to_string(),
                found: claimed.name,
            });
        }
        let keys =
            history
                .keys(&claimed.name_record)
                .ok_or_else(|| ReleaseError::UnknownNameRecord {
                    name: claimed.name.clone(),
                    record: claimed.name_record,
                })?;
        let release = opened.verify(keys)?;
        let package = release.check_content()?.clone();
        Ok(Self {
            digest: opened.digest(),
            release,
            package,
        })
    }

    /// Open a release that was verified before, when its digest was pinned.
    ///
    /// The digest covers the whole content, so the signatures are not needed again.
    pub fn from_pinned(
        envelope: &Envelope,
        name: &str,
        pinned: &Digest,
    ) -> Result<Self, ReleaseError> {
        let opened = envelope.open::<Release>()?;
        let digest = opened.digest();
        if digest != *pinned {
            return Err(ReleaseError::OtherDigest {
                expected: *pinned,
                found: digest,
            });
        }
        let release = opened.parse_unverified()?;
        if release.name != name {
            return Err(ReleaseError::OtherName {
                expected: name.to_string(),
                found: release.name,
            });
        }
        let package = release.check_content()?.clone();
        Ok(Self {
            digest,
            release,
            package,
        })
    }

    /// Digest that identifies the release.
    pub fn digest(&self) -> Digest {
        self.digest
    }

    pub fn release(&self) -> &Release {
        &self.release
    }

    /// Archive of the package.
    pub fn package(&self) -> &Artifact {
        &self.package
    }
}

/// Whether a text can be shown as the name of an author or a model
fn is_credit_name(name: &str) -> bool {
    !name.trim().is_empty() && !name.contains(char::is_control)
}

/// Check that a release has authors and that each of them has a name.
fn check_authors(authors: &[String]) -> Result<(), ReleaseError> {
    if authors.is_empty() || !authors.iter().all(|author| is_credit_name(author)) {
        return Err(ReleaseError::AuthorNames);
    }
    Ok(())
}

/// Check that each declared model has a name.
fn check_ai_use(ai: Option<&AiUse>) -> Result<(), ReleaseError> {
    let all_named = ai
        .into_iter()
        .flat_map(|ai| [&ai.code, &ai.samples])
        .flatten()
        .flatten()
        .all(|model| is_credit_name(model));
    if !all_named {
        return Err(ReleaseError::AiModelName);
    }
    Ok(())
}

fn check_dependencies(release: &Release) -> Result<(), ReleaseError> {
    let own_module = module_name(&release.name);
    let modules = release
        .dependencies
        .iter()
        .map(|dependency| {
            validate_package_name(&dependency.name)?;
            let module = module_name(&dependency.name);
            if module == own_module {
                Err(ReleaseError::OwnModule(dependency.name.clone()))
            } else {
                Ok(module)
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut seen = BTreeSet::new();
    modules
        .iter()
        .find(|module| !seen.insert(*module))
        .map_or(Ok(()), |module| {
            Err(ReleaseError::DuplicateDependency(module.clone()))
        })
}

fn check_artifacts(artifacts: &[Artifact]) -> Result<(), ReleaseError> {
    let is_text = |text: &str| !text.is_empty() && !text.contains(char::is_control);
    let misfit = artifacts.iter().find(|artifact| {
        let fields = (
            artifact.path.as_deref(),
            artifact.target.as_deref(),
            artifact.abi.as_deref(),
        );
        !match (artifact.kind, fields) {
            (ArtifactKind::Package, (None, None, None)) => true,
            (ArtifactKind::Asset, (Some(_), None, None)) => true,
            (ArtifactKind::Plugin, (None, Some(target), Some(abi))) => {
                is_text(target) && is_text(abi)
            }
            _ => false,
        }
    });
    if let Some(artifact) = misfit {
        return Err(ReleaseError::ArtifactFields(artifact.digest));
    }
    validate_package_paths(artifacts.iter().filter_map(|a| a.path.as_deref()))?;
    let mut seen = BTreeSet::new();
    artifacts
        .iter()
        .filter_map(|artifact| artifact.target.as_ref().zip(artifact.abi.as_ref()))
        .find(|plugin| !seen.insert(*plugin))
        .map_or(Ok(()), |(target, abi)| {
            Err(ReleaseError::DuplicatePlugin {
                target: target.clone(),
                abi: abi.clone(),
            })
        })
}

fn package_archive(artifacts: &[Artifact]) -> Result<&Artifact, ReleaseError> {
    let packages: Vec<&Artifact> = artifacts
        .iter()
        .filter(|artifact| artifact.kind == ArtifactKind::Package)
        .collect();
    match packages.as_slice() {
        [package] => Ok(package),
        packages => Err(ReleaseError::PackageArchives(packages.len())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::PublicKey;
    use crate::name_record::{NameRecord, NameRecordVersion};
    use ed25519_dalek::SigningKey;

    const REGISTRY: &str = "https://registry.example.com";
    const NAME: &str = "my-synth";

    fn key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    fn name_record(seed: u8, previous: Option<Digest>, signers: &[u8]) -> Envelope {
        let record = NameRecord {
            schema_version: NameRecordVersion::V1,
            registry: REGISTRY.to_string(),
            name: NAME.to_string(),
            keys: vec![PublicKey::from(&key(seed))],
            previous,
            reset: false,
            created_at: "2026-12-27T00:00:00Z".to_string(),
        };
        let keys: Vec<SigningKey> = signers.iter().map(|seed| key(*seed)).collect();
        Envelope::sign(&record, &keys.iter().collect::<Vec<_>>()).unwrap()
    }

    fn history(envelopes: &[Envelope]) -> NameHistory {
        NameHistory::verify(REGISTRY, NAME, envelopes).unwrap()
    }

    fn artifact(kind: ArtifactKind) -> Artifact {
        Artifact {
            kind,
            digest: Digest::of(b"archive"),
            size: 7,
            media_type: "application/gzip".to_string(),
            path: (kind == ArtifactKind::Asset).then(|| "samples/kick.wav".to_string()),
            target: (kind == ArtifactKind::Plugin).then(|| "aarch64-apple-darwin".to_string()),
            abi: (kind == ArtifactKind::Plugin).then(|| "1".to_string()),
        }
    }

    fn dependency(name: &str) -> ReleaseDependency {
        ReleaseDependency {
            name: name.to_string(),
            version_req: "^1.0".parse().unwrap(),
        }
    }

    fn release(name_record: Digest) -> Release {
        Release {
            schema_version: ReleaseVersion::V1,
            name: NAME.to_string(),
            name_record,
            version: Version::new(1, 2, 3),
            created_at: "2026-12-27T00:00:00Z".to_string(),
            mimium_req: Some(">=4.1".parse().unwrap()),
            dependencies: vec![dependency("my-reverb")],
            artifacts: vec![
                artifact(ArtifactKind::Asset),
                artifact(ArtifactKind::Package),
            ],
            metadata: ReleaseMetadata {
                title: None,
                authors: vec!["a".to_string()],
                license: "MIT".to_string(),
                samples_license: None,
                url: None,
                ai: None,
            },
        }
    }

    fn verify(
        release: &Release,
        signer: u8,
        history: &NameHistory,
    ) -> Result<VerifiedRelease, ReleaseError> {
        VerifiedRelease::verify(&Envelope::sign(release, &[&key(signer)]).unwrap(), history)
    }

    #[test]
    fn models_need_names() {
        let check = |code: &[&str], samples: &[&str]| {
            let models = |names: &[&str]| Some(names.iter().map(|name| name.to_string()).collect());
            let mut release = release(Digest::of(b""));
            release.metadata.ai = Some(AiUse {
                code: models(code),
                samples: models(samples),
            });
            release.check_content().map(|_| ())
        };
        assert!(check(&[], &[]).is_ok());
        assert!(check(&["Some Model 1"], &["Some Model 2"]).is_ok());
        assert!(matches!(check(&[""], &[]), Err(ReleaseError::AiModelName)));
        assert!(matches!(
            check(&[], &["a\u{1b}[2J"]),
            Err(ReleaseError::AiModelName)
        ));
    }

    #[test]
    fn release_needs_named_authors() {
        let check = |authors: &[&str]| {
            let mut release = release(Digest::of(b""));
            release.metadata.authors = authors.iter().map(|name| name.to_string()).collect();
            release.check_content().map(|_| ())
        };
        assert!(check(&["Ann", "Some Model 1"]).is_ok());
        assert!(matches!(check(&[]), Err(ReleaseError::AuthorNames)));
        assert!(matches!(
            check(&["Ann", " "]),
            Err(ReleaseError::AuthorNames)
        ));
    }

    #[test]
    fn release_stays_valid_after_a_rotation() {
        let first = name_record(1, None, &[1]);
        let before = history(std::slice::from_ref(&first));
        let old = release(before.owner());
        let digest = verify(&old, 1, &before).unwrap().digest();

        let second = name_record(2, Some(before.owner()), &[1, 2]);
        let after = history(&[first, second]);
        let verified = verify(&old, 1, &after).unwrap();
        assert_eq!(verified.digest(), digest);
        assert_eq!(verified.package().kind, ArtifactKind::Package);

        // The old key cannot sign under the new record, nor the new key under the old one.
        assert!(matches!(
            verify(&release(after.owner()), 1, &after),
            Err(ReleaseError::Envelope(EnvelopeError::NotSigned))
        ));
        assert!(matches!(
            verify(&old, 2, &after),
            Err(ReleaseError::Envelope(EnvelopeError::NotSigned))
        ));
        assert!(verify(&release(after.owner()), 2, &after).is_ok());
    }

    #[test]
    fn pinned_release_needs_no_owner() {
        let release = release(Digest::of(b"record"));
        let envelope = Envelope::sign(&release, &[&key(1)]).unwrap();
        let digest = envelope.open::<Release>().unwrap().digest();
        let pinned = VerifiedRelease::from_pinned(&envelope, NAME, &digest).unwrap();
        assert_eq!(pinned.release(), &release);
        assert!(matches!(
            VerifiedRelease::from_pinned(&envelope, "other", &digest),
            Err(ReleaseError::OtherName { .. })
        ));
        assert!(matches!(
            VerifiedRelease::from_pinned(&envelope, NAME, &Digest::of(b"other")),
            Err(ReleaseError::OtherDigest { .. })
        ));
    }

    #[test]
    fn release_of_another_name_or_owner_is_rejected() {
        let history = history(&[name_record(1, None, &[1])]);
        let other_name = Release {
            name: "other".to_string(),
            ..release(history.owner())
        };
        assert!(matches!(
            verify(&other_name, 1, &history),
            Err(ReleaseError::OtherName { .. })
        ));
        assert!(matches!(
            verify(&release(Digest::of(b"other record")), 1, &history),
            Err(ReleaseError::UnknownNameRecord { .. })
        ));
    }

    #[test]
    fn ambiguous_content_is_rejected() {
        let history = history(&[name_record(1, None, &[1])]);
        let valid = release(history.owner());
        let same_module = Release {
            dependencies: vec![dependency("my-reverb"), dependency("my_reverb")],
            ..valid.clone()
        };
        assert!(matches!(
            verify(&same_module, 1, &history),
            Err(ReleaseError::DuplicateDependency(module)) if module == "my_reverb"
        ));
        ["my-synth", "my_synth"].iter().for_each(|name| {
            let own_module = Release {
                dependencies: vec![dependency(name)],
                ..valid.clone()
            };
            assert!(matches!(
                verify(&own_module, 1, &history),
                Err(ReleaseError::OwnModule(found)) if found == *name
            ));
        });
        [0, 2].iter().for_each(|count| {
            let release = Release {
                artifacts: vec![artifact(ArtifactKind::Package); *count],
                ..valid.clone()
            };
            assert!(matches!(
                verify(&release, 1, &history),
                Err(ReleaseError::PackageArchives(found)) if found == *count
            ));
        });
    }

    #[test]
    fn artifacts_have_the_fields_of_their_kind() {
        let history = history(&[name_record(1, None, &[1])]);
        let check = |others: Vec<Artifact>| {
            let artifacts = [artifact(ArtifactKind::Package)]
                .into_iter()
                .chain(others)
                .collect();
            let release = Release {
                artifacts,
                ..release(history.owner())
            };
            verify(&release, 1, &history)
        };
        let asset = artifact(ArtifactKind::Asset);
        let plugin = artifact(ArtifactKind::Plugin);
        let newer = Artifact {
            abi: Some("2".to_string()),
            ..plugin.clone()
        };
        assert!(check(vec![asset.clone(), plugin.clone(), newer]).is_ok());

        assert!(matches!(
            check(vec![plugin.clone(), plugin.clone()]),
            Err(ReleaseError::DuplicatePlugin { .. })
        ));
        assert!(matches!(
            check(vec![asset.clone(), asset.clone()]),
            Err(ReleaseError::AssetPath(PackagePathError::Duplicate(_)))
        ));
        let with_path = |path: Option<&str>| Artifact {
            path: path.map(str::to_string),
            ..asset.clone()
        };
        assert!(matches!(
            check(vec![with_path(Some("../../.ssh/config"))]),
            Err(ReleaseError::AssetPath(PackagePathError::NotInside(_)))
        ));
        let without_abi = Artifact {
            abi: None,
            ..plugin
        };
        [with_path(None), without_abi]
            .into_iter()
            .for_each(|artifact| {
                assert!(matches!(
                    check(vec![artifact]),
                    Err(ReleaseError::ArtifactFields(_))
                ));
            });
    }

    #[test]
    fn version_length_is_limited() {
        let history = history(&[name_record(1, None, &[1])]);
        let with_length = |length: usize| Release {
            version: format!("1.0.0-{}", "a".repeat(length - 6)).parse().unwrap(),
            ..release(history.owner())
        };
        assert!(verify(&with_length(MAX_VERSION_LENGTH), 1, &history).is_ok());
        assert!(matches!(
            verify(&with_length(MAX_VERSION_LENGTH + 1), 1, &history),
            Err(ReleaseError::VersionTooLong(_))
        ));
    }

    #[test]
    fn only_metadata_may_have_unknown_fields() {
        let valid = serde_json::to_string(&release(Digest::of(b"record"))).unwrap();
        let metadata = valid.replace("\"license\"", "\"bpm\":120,\"license\"");
        assert!(serde_json::from_str::<Release>(&metadata).is_ok());
        let artifact = valid.replace("\"size\"", "\"optional\":true,\"size\"");
        assert!(serde_json::from_str::<Release>(&artifact).is_err());
    }
}
