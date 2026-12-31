//! Changing the keys that own a package name

use crate::error::{error_chain, FileError, FileOperation};
use crate::key::{create_key, key_file, public_key, signing_key, KeyError};
use crate::publish::now;
use crate::registry::{Registry, RegistryError};
use ed25519_dalek::SigningKey;
use mmmpm_common::crypto::{Digest, PublicKey};
use mmmpm_common::dsse::{Envelope, EnvelopeError};
use mmmpm_common::name_record::{NameRecord, NameRecordVersion, MAX_KEYS};
use mmmpm_common::{validate_package_name, PackageNameError};
use mmmpm_signer::keystore;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Number of digits of a public key in the name of a replaced key file
const SHORT_KEY_LENGTH: usize = 8;

/// Failure to change the owners of a name
#[derive(Debug, Error)]
pub enum OwnerError {
    #[error(transparent)]
    Name(#[from] PackageNameError),
    #[error(transparent)]
    Key(#[from] KeyError),
    #[error(transparent)]
    Registry(#[from] RegistryError),
    #[error(transparent)]
    File(#[from] FileError),
    #[error("'{name}' is not registered in {registry}")]
    UnknownName { name: String, registry: String },
    #[error("The name '{name}' does not belong to the key {key}")]
    NotOwner { name: String, key: String },
    #[error("'{name}' already belongs to the key {key}")]
    AlreadyOwner { name: String, key: String },
    #[error("'{0}' already has {MAX_KEYS} keys, which is the limit")]
    TooManyKeys(String),
    #[error("This is your own key. Replace it with 'mmmpm key rotate', or let another owner of '{0}' remove it")]
    OwnKey(String),
    #[error("{} contains your current key, so there is nothing to replace", .0.display())]
    SameKey(PathBuf),
    #[error("No package has the new key. Correct the cause, and repeat the command")]
    NothingRotated,
    #[error("Some packages still have the old key. Correct the cause, and run: {command}")]
    PartlyRotated { command: String },
    #[error("The packages have the new key in {}, but it could not replace {}. Keep both files, and move the new one there yourself", .new_file.display(), .current.display())]
    Switch {
        new_file: PathBuf,
        current: PathBuf,
        source: io::Error,
    },
    #[error("Failed to sign the name record")]
    Sign(#[from] EnvelopeError),
}

/// Latest owners of a name
struct Owners {
    name: String,
    record: Digest,
    keys: Vec<PublicKey>,
}

impl Owners {
    async fn of(registry: &Registry, name: &str) -> Result<Self, OwnerError> {
        validate_package_name(name)?;
        registry
            .name_history(name)
            .await?
            .and_then(|history| {
                let record = history.owner();
                let keys = history.keys(&record)?.to_vec();
                Some(Self {
                    name: name.to_string(),
                    record,
                    keys,
                })
            })
            .ok_or_else(|| OwnerError::UnknownName {
                name: name.to_string(),
                registry: registry.url().to_string(),
            })
    }

    fn check_contains(&self, key: &PublicKey) -> Result<(), OwnerError> {
        if self.keys.contains(key) {
            Ok(())
        } else {
            Err(OwnerError::NotOwner {
                name: self.name.clone(),
                key: key.to_string(),
            })
        }
    }

    /// Pass the name on to `keys`, and show them.
    async fn replace(
        &self,
        registry: &Registry,
        keys: Vec<PublicKey>,
        signers: &[&SigningKey],
    ) -> Result<(), OwnerError> {
        let record = NameRecord {
            schema_version: NameRecordVersion::V1,
            registry: registry.url().to_string(),
            name: self.name.clone(),
            keys,
            previous: Some(self.record),
            reset: false,
            created_at: now(),
        };
        let envelope = Envelope::sign(&record, signers)?;
        registry.publish_name_record(&envelope).await?;
        let own: Vec<PublicKey> = signers.iter().map(|key| PublicKey::from(*key)).collect();
        print_owners(&self.name, &record.keys, &own);
        Ok(())
    }
}

/// Print the keys that own a name.
pub async fn handle_key_list(name: &str, registry: Option<&str>) -> Result<(), OwnerError> {
    let owners = Owners::of(&Registry::select(registry)?, name).await?;
    // Everyone can look up the owners, also without a key.
    let own: Vec<PublicKey> = public_key(&key_file()?).into_iter().collect();
    print_owners(name, &owners.keys, &own);
    Ok(())
}

/// Let another key publish a package, too.
pub async fn handle_key_add(
    name: &str,
    key: &PublicKey,
    registry: Option<&str>,
) -> Result<(), OwnerError> {
    let registry = Registry::select(registry)?;
    let path = key_file()?;
    let owners = Owners::of(&registry, name).await?;
    owners.check_contains(&public_key(&path)?)?;
    if owners.keys.contains(key) {
        return Err(OwnerError::AlreadyOwner {
            name: name.to_string(),
            key: key.to_string(),
        });
    }
    if owners.keys.len() >= MAX_KEYS {
        return Err(OwnerError::TooManyKeys(name.to_string()));
    }
    let keys = owners.keys.iter().chain([key]).copied().collect();
    owners
        .replace(&registry, keys, &[&signing_key(&path)?])
        .await
}

/// Take the right to publish a package from another key.
pub async fn handle_key_remove(
    name: &str,
    key: &PublicKey,
    registry: Option<&str>,
) -> Result<(), OwnerError> {
    let registry = Registry::select(registry)?;
    let path = key_file()?;
    let own = public_key(&path)?;
    let owners = Owners::of(&registry, name).await?;
    owners.check_contains(&own)?;
    owners.check_contains(key)?;
    if *key == own {
        return Err(OwnerError::OwnKey(name.to_string()));
    }
    let keys = owners
        .keys
        .iter()
        .filter(|owner| *owner != key)
        .copied()
        .collect();
    owners
        .replace(&registry, keys, &[&signing_key(&path)?])
        .await
}

/// Replace a key of the author by a new one in all named packages.
///
/// Without `from`, this creates the new key and makes it the current one at the end. If it is
/// interrupted, repeating it continues with the same new key. With `from`, the current key
/// replaces the one in that file.
pub async fn handle_key_rotate(
    names: &[String],
    from: Option<&Path>,
    no_passphrase: bool,
    registry_url: Option<&str>,
) -> Result<(), OwnerError> {
    let registry = Registry::select(registry_url)?;
    let current = resolve_link(key_file()?)?;
    let (old_file, new_file) = match from {
        Some(from) => (from.to_path_buf(), current.clone()),
        None => (current.clone(), with_suffix(&current, ".new")),
    };
    let old = public_key(&old_file)?;
    let new = if from.is_some() || new_file.exists() {
        Some(public_key(&new_file)?)
    } else {
        None
    };
    if new == Some(old) {
        return Err(OwnerError::SameKey(old_file));
    }

    // Everything is looked up first, so that a wrong name does not stop the change halfway.
    let mut done = Vec::new();
    let mut pending = Vec::new();
    for name in names.iter().collect::<BTreeSet<_>>() {
        let owners = Owners::of(&registry, name).await?;
        if !owners.keys.contains(&old) && new.is_some_and(|new| owners.keys.contains(&new)) {
            println!("'{name}' has the new key already");
            done.push(owners);
        } else {
            owners.check_contains(&old)?;
            pending.push(owners);
        }
    }

    let old_key = signing_key(&old_file)?;
    let new_key = match new {
        Some(_) if from.is_none() => {
            println!("Continuing with the key in {}", new_file.display());
            signing_key(&new_file)?
        }
        Some(_) => signing_key(&new_file)?,
        None => create_key(&new_file, no_passphrase)?,
    };
    let new = PublicKey::from(&new_key);
    let backup = match from {
        Some(from) => from.to_path_buf(),
        None => {
            let backup = with_suffix(&current, &format!(".old-{}", short(&old)));
            keystore::copy(&current, &backup).map_err(KeyError::from)?;
            backup
        }
    };

    let mut failed = Vec::new();
    for owners in pending {
        let others = owners
            .keys
            .iter()
            .filter(|key| **key != old && **key != new);
        let keys = others.chain([&new]).copied().collect();
        match owners.replace(&registry, keys, &[&old_key, &new_key]).await {
            Ok(()) => done.push(owners),
            Err(error) => {
                eprintln!(
                    "'{}' keeps the old key: {}",
                    owners.name,
                    error_chain(&error)
                );
                failed.push(owners.name);
            }
        }
    }
    if done.is_empty() {
        return Err(OwnerError::NothingRotated);
    }
    if from.is_none() {
        fs::rename(&new_file, &current).map_err(|source| OwnerError::Switch {
            new_file,
            current: current.clone(),
            source,
        })?;
        println!(
            "Your key is now {new}. Keep a copy of {} and its passphrase in a safe place.",
            current.display()
        );
        println!("The old key is in {}. Packages that you did not name still belong to it. To change one later:", backup.display());
        println!("  {}", rotate_later("<package>", &backup, registry_url));
    }
    let shared: Vec<&str> = done
        .iter()
        .filter(|owners| owners.keys.iter().any(|key| *key != old && *key != new))
        .map(|owners| owners.name.as_str())
        .collect();
    if !shared.is_empty() {
        println!(
            "Other keys can still publish {}. If someone had your old key, they may have added one. Check them with 'mmmpm key list', and remove those that you do not know with 'mmmpm key remove'.",
            shared.join(", ")
        );
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(OwnerError::PartlyRotated {
            command: rotate_later(&failed.join(" "), &backup, registry_url),
        })
    }
}

/// Command that replaces the old key in packages that still have it
fn rotate_later(names: &str, old_file: &Path, registry: Option<&str>) -> String {
    let registry = registry
        .map(|url| format!(" --registry {url}"))
        .unwrap_or_default();
    format!(
        "mmmpm key rotate {names} --from \"{}\"{registry}",
        old_file.display()
    )
}

/// File to which a symbolic link leads, so that a new key replaces the file and not the link
fn resolve_link(path: PathBuf) -> Result<PathBuf, FileError> {
    if path.is_symlink() {
        fs::canonicalize(&path).map_err(FileError::at(FileOperation::Read, &path))
    } else {
        Ok(path)
    }
}

fn print_owners(name: &str, keys: &[PublicKey], own: &[PublicKey]) {
    println!("Keys that can publish '{name}':");
    keys.iter().for_each(|key| {
        let note = if own.contains(key) { " (yours)" } else { "" };
        println!("  {key}{note}");
    });
}

/// First digits of a key, without the prefix
fn short(key: &PublicKey) -> String {
    key.to_string()
        .rsplit(':')
        .next()
        .unwrap_or_default()
        .chars()
        .take(SHORT_KEY_LENGTH)
        .collect()
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut text = OsString::from(path);
    text.push(suffix);
    text.into()
}
