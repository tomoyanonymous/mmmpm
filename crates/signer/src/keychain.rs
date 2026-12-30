//! Passphrase of a key in the keychain of the operating system
//!
//! The keychain never gets the key itself. See ADR-0006.

use keyring::{Entry, Error};
use mmmpm_common::crypto::PublicKey;
use std::thread;
use thiserror::Error as ThisError;

/// Name under which the keychain shows the passphrases
const SERVICE: &str = "mmmpm";

/// Failure to use the keychain, for example because the system has none
#[derive(Debug, ThisError)]
pub enum KeychainError {
    #[error(transparent)]
    Keychain(#[from] Error),
    #[error("The access to the keychain was interrupted")]
    Interrupted,
}

/// Store the passphrase of a key.
pub fn set(key: &PublicKey, passphrase: &str) -> Result<(), KeychainError> {
    let passphrase = passphrase.to_string();
    with_entry(key, move |entry| entry.set_password(&passphrase))
}

/// Read the passphrase of a key, if it was stored.
pub fn get(key: &PublicKey) -> Result<Option<String>, KeychainError> {
    with_entry(key, |entry| match entry.get_password() {
        Ok(passphrase) => Ok(Some(passphrase)),
        Err(Error::NoEntry) => Ok(None),
        Err(error) => Err(error),
    })
}

/// Remove the passphrase of a key. It does not have to exist.
pub fn remove(key: &PublicKey) -> Result<(), KeychainError> {
    with_entry(key, |entry| match entry.delete_credential() {
        Err(Error::NoEntry) => Ok(()),
        result => result,
    })
}

/// Use the entry of a key on another thread, because the client for Linux blocks on its own
/// runtime, which is not possible on a thread that already runs one.
fn with_entry<T: Send + 'static>(
    key: &PublicKey,
    action: impl FnOnce(&Entry) -> Result<T, Error> + Send + 'static,
) -> Result<T, KeychainError> {
    let user = key.to_string();
    thread::spawn(move || action(&Entry::new(SERVICE, &user)?))
        .join()
        .map_err(|_| KeychainError::Interrupted)?
        .map_err(KeychainError::Keychain)
}
