//! Withdrawing published versions

use crate::key::{author_public_key, author_signing_key, KeyError};
use crate::publish::now;
use crate::registry::{Registry, RegistryError};
use mmmpm_common::crypto::PublicKey;
use mmmpm_common::dsse::{Envelope, EnvelopeError};
use mmmpm_common::name_record::{NameRecord, NameRecordVersion};
use mmmpm_common::yank::{Yank, YankVersion};
use mmmpm_common::{validate_package_name, PackageNameError};
use semver::Version;
use std::cmp::Ordering;
use thiserror::Error;

/// Failure to withdraw a version, or to ask for a name
#[derive(Debug, Error)]
pub enum YankError {
    #[error(transparent)]
    Name(#[from] PackageNameError),
    #[error(transparent)]
    Key(#[from] KeyError),
    #[error(transparent)]
    Registry(#[from] RegistryError),
    #[error("'{name}' is not registered in {registry}")]
    UnknownName { name: String, registry: String },
    #[error("'{name}' has no version {version}")]
    UnknownVersion { name: String, version: Version },
    #[error("The name '{name}' belongs to someone else. Your key is {key}")]
    NotOwner { name: String, key: PublicKey },
    #[error("The name '{0}' already belongs to your key")]
    AlreadyOwner(String),
    #[error("Failed to sign the request")]
    Sign(#[from] EnvelopeError),
    #[error("Failed to write the request")]
    Serialize(#[from] serde_json::Error),
}

/// Withdraw a version, or allow it again with `undo`.
pub async fn handle_yank(
    name: &str,
    version: &Version,
    undo: bool,
    registry: Option<&str>,
) -> Result<(), YankError> {
    validate_package_name(name)?;
    let registry = Registry::select(registry)?;
    let unknown_name = || YankError::UnknownName {
        name: name.to_string(),
        registry: registry.url().to_string(),
    };
    let history = registry
        .name_history(name)
        .await?
        .ok_or_else(unknown_name)?;
    let owner = history.owner();
    let key = author_public_key()?;
    if !history.keys(&owner).is_some_and(|keys| keys.contains(&key)) {
        return Err(YankError::NotOwner {
            name: name.to_string(),
            key,
        });
    }
    let release = registry
        .work(name)
        .await?
        .ok_or_else(unknown_name)?
        .releases
        .into_iter()
        // Like the registry, this ignores build metadata.
        .find(|release| release.version.cmp_precedence(version) == Ordering::Equal)
        .ok_or_else(|| YankError::UnknownVersion {
            name: name.to_string(),
            version: version.clone(),
        })?;
    if release.yanked != undo {
        let state = if undo { "not yanked" } else { "already yanked" };
        println!("{name} {} is {state}", release.version);
        return Ok(());
    }
    let statement = Yank {
        schema_version: YankVersion::V1,
        name: name.to_string(),
        name_record: owner,
        release: release.digest,
        yanked: !undo,
        previous: release.last_yank,
        created_at: now(),
    };
    let envelope = Envelope::sign(&statement, &[&author_signing_key()?])?;
    registry.publish_yank(&envelope).await?;
    if undo {
        println!("{name} {} can be selected again", release.version);
    } else {
        println!(
            "Yanked {name} {}. Projects that have it in mmmpm.lock can still install it",
            release.version
        );
    }
    Ok(())
}

/// Print a signed request with which the operator of the registry can give a name to the author.
pub async fn handle_request_reset(name: &str, registry: Option<&str>) -> Result<(), YankError> {
    validate_package_name(name)?;
    let registry = Registry::select(registry)?;
    let history = registry
        .name_history(name)
        .await?
        .ok_or_else(|| YankError::UnknownName {
            name: name.to_string(),
            registry: registry.url().to_string(),
        })?;
    let owner = history.owner();
    let key = author_public_key()?;
    if history.keys(&owner).is_some_and(|keys| keys.contains(&key)) {
        return Err(YankError::AlreadyOwner(name.to_string()));
    }
    let record = NameRecord {
        schema_version: NameRecordVersion::V1,
        registry: registry.url().to_string(),
        name: name.to_string(),
        keys: vec![key],
        previous: Some(owner),
        reset: true,
        created_at: now(),
    };
    let envelope = Envelope::sign(&record, &[&author_signing_key()?])?;
    println!("{}", serde_json::to_string_pretty(&envelope)?);
    eprintln!(
        "Send this request to the operator of {}. It changes nothing by itself",
        registry.url()
    );
    Ok(())
}
