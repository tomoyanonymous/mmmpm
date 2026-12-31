//! Commands for the key that signs the packages of an author

use crate::error::error_chain;
use crate::prompt;
use ed25519_dalek::SigningKey;
use mmmpm_common::crypto::PublicKey;
use mmmpm_signer::keychain::{self, KeychainError};
use mmmpm_signer::keystore::{self, KeyStoreError};
use std::cell::Cell;
use std::env;
use std::io;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Environment variable with the path of the key file
const KEY_FILE_ENV: &str = "MMMPM_KEY_FILE";
/// Environment variable with the passphrase, for use without a terminal
const KEY_PASSPHRASE_ENV: &str = "MMMPM_KEY_PASSPHRASE";

/// Failure of a key command
#[derive(Debug, Error)]
pub enum KeyError {
    #[error("Could not determine home directory")]
    HomeDirectory,
    #[error(transparent)]
    KeyStore(#[from] KeyStoreError),
    #[error("Create a key with 'mmmpm key new'")]
    NoKey(#[source] KeyStoreError),
    #[error("Failed to ask for the passphrase. Without a terminal, set {KEY_PASSPHRASE_ENV}")]
    Prompt(#[source] io::Error),
    #[error("Failed to use the keychain of the operating system")]
    Keychain(#[from] KeychainError),
    #[error("The key is stored without a passphrase, so there is nothing to remember")]
    NotEncrypted,
    #[error("The passphrases differ")]
    PassphrasesDiffer,
    #[error("The passphrase is empty. Use --no-passphrase to store the key unencrypted")]
    EmptyPassphrase,
}

/// Create the key of the author.
pub fn handle_key_new(no_passphrase: bool) -> Result<(), KeyError> {
    let key = create_key(&key_file()?, no_passphrase)?;
    println!("Public key: {}", PublicKey::from(&key));
    println!("Keep a copy of this file and its passphrase in a safe place. Without them, you cannot publish new versions of your packages.");
    Ok(())
}

/// Create a key in a new file.
pub(crate) fn create_key(path: &Path, no_passphrase: bool) -> Result<SigningKey, KeyError> {
    if path.exists() {
        return Err(KeyStoreError::Exists(path.to_path_buf()).into());
    }
    let passphrase = if no_passphrase {
        None
    } else {
        Some(new_passphrase()?)
    };
    let public_key = keystore::create(path, passphrase.as_deref())?;
    println!("Created {}", path.display());
    if let Some(passphrase) = passphrase.as_deref().filter(|_| can_ask()) {
        offer_keychain(&public_key, passphrase)?;
    }
    keystore::load(path, || Ok(passphrase.unwrap_or_default()))
}

/// Print the public key of the author.
pub fn handle_key_show() -> Result<(), KeyError> {
    println!("{}", author_public_key()?);
    Ok(())
}

/// Keep the passphrase in the keychain of the operating system.
pub fn handle_key_remember() -> Result<(), KeyError> {
    let public_key = author_public_key()?;
    let path = key_file()?;
    let used = Cell::new(None);
    // The passphrase is only stored after it opened the key.
    keystore::load(&path, || {
        let passphrase = given_passphrase(&path)?;
        used.set(Some(passphrase.clone()));
        Ok::<_, KeyError>(passphrase)
    })?;
    let passphrase = used.take().ok_or(KeyError::NotEncrypted)?;
    keychain::set(&public_key, &passphrase)?;
    println!("The keychain keeps the passphrase of {}", path.display());
    Ok(())
}

/// Remove the passphrase from the keychain of the operating system.
pub fn handle_key_forget() -> Result<(), KeyError> {
    keychain::remove(&author_public_key()?)?;
    println!("The keychain does not keep the passphrase");
    Ok(())
}

/// Public key of the author.
pub fn author_public_key() -> Result<PublicKey, KeyError> {
    public_key(&key_file()?)
}

/// Public key in a key file.
pub(crate) fn public_key(path: &Path) -> Result<PublicKey, KeyError> {
    keystore::public_key(path).map_err(|error| match error {
        KeyStoreError::Missing(_) => KeyError::NoKey(error),
        other => other.into(),
    })
}

/// Key of the author for signing.
pub fn author_signing_key() -> Result<SigningKey, KeyError> {
    signing_key(&key_file()?)
}

/// Key for signing in a key file.
///
/// The passphrase comes from the environment, the keychain, or the terminal.
pub(crate) fn signing_key(path: &Path) -> Result<SigningKey, KeyError> {
    let public_key = public_key(path)?;
    let from_keychain = Cell::new(false);
    let key = keystore::load(path, || {
        if env::var_os(KEY_PASSPHRASE_ENV).is_none() {
            // Without a usable keychain, the author can still enter the passphrase.
            if let Ok(Some(passphrase)) = keychain::get(&public_key) {
                from_keychain.set(true);
                return Ok(passphrase);
            }
        }
        given_passphrase(path)
    });
    match key {
        // The passphrase was changed after the keychain stored it.
        Err(KeyError::KeyStore(KeyStoreError::WrongPassphrase(_))) if from_keychain.get() => {
            eprintln!("The passphrase in the keychain is out of date. Update it with 'mmmpm key remember'");
            keystore::load(path, || given_passphrase(path))
        }
        key => key,
    }
}

/// Passphrase of an existing key from the environment or the terminal
fn given_passphrase(path: &Path) -> Result<String, KeyError> {
    env::var(KEY_PASSPHRASE_ENV).or_else(|_| {
        rpassword::prompt_password(format!("Passphrase of {}: ", path.display()))
            .map_err(KeyError::Prompt)
    })
}

/// Whether the author entered the passphrase, and can also answer a question
fn can_ask() -> bool {
    env::var_os(KEY_PASSPHRASE_ENV).is_none() && prompt::can_ask()
}

/// Ask whether the keychain should keep the passphrase. The key exists already, so a keychain
/// that fails is not an error.
fn offer_keychain(public_key: &PublicKey, passphrase: &str) -> Result<(), KeyError> {
    let question = "Keep the passphrase in the keychain of your system? Other programs that you run may then be able to read it.";
    if prompt::confirm(question).map_err(KeyError::Prompt)? {
        if let Err(error) = keychain::set(public_key, passphrase) {
            eprintln!(
                "The keychain cannot be used: {}. mmmpm will ask for the passphrase",
                error_chain(&error)
            );
        }
    }
    Ok(())
}

/// File with the current key of the author.
pub(crate) fn key_file() -> Result<PathBuf, KeyError> {
    env::var_os(KEY_FILE_ENV)
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".mmmpm").join("keys").join("author")))
        .ok_or(KeyError::HomeDirectory)
}

fn new_passphrase() -> Result<String, KeyError> {
    let passphrase = match env::var(KEY_PASSPHRASE_ENV) {
        Ok(passphrase) => passphrase,
        Err(_) => {
            let ask = |label| rpassword::prompt_password(label).map_err(KeyError::Prompt);
            let passphrase = ask("Passphrase for the new key: ")?;
            if !passphrase.is_empty() && passphrase != ask("Repeat the passphrase: ")? {
                return Err(KeyError::PassphrasesDiffer);
            }
            passphrase
        }
    };
    if passphrase.is_empty() {
        return Err(KeyError::EmptyPassphrase);
    }
    Ok(passphrase)
}
