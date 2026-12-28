//! Commands for the key that signs the packages of an author

use mmmpm_signer::keystore::{self, KeyStoreError};
use std::env;
use std::io;
use std::path::PathBuf;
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
    #[error("The passphrases differ")]
    PassphrasesDiffer,
    #[error("The passphrase is empty. Use --no-passphrase to store the key unencrypted")]
    EmptyPassphrase,
}

/// Create the key of the author.
pub fn handle_key_new(no_passphrase: bool) -> Result<(), KeyError> {
    let path = key_file()?;
    if path.exists() {
        return Err(KeyStoreError::Exists(path).into());
    }
    let passphrase = if no_passphrase {
        None
    } else {
        Some(new_passphrase()?)
    };
    let public_key = keystore::create(&path, passphrase.as_deref())?;
    println!("Created {}", path.display());
    println!("Public key: {public_key}");
    println!("Keep a copy of this file and its passphrase in a safe place. Without them, you cannot publish new versions of your packages.");
    Ok(())
}

/// Print the public key of the author.
pub fn handle_key_show() -> Result<(), KeyError> {
    let public_key = keystore::public_key(&key_file()?).map_err(|error| match error {
        KeyStoreError::Missing(_) => KeyError::NoKey(error),
        other => other.into(),
    })?;
    println!("{public_key}");
    Ok(())
}

fn key_file() -> Result<PathBuf, KeyError> {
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
