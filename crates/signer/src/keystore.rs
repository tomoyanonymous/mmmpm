//! Storage of a signing key in a file
//!
//! The file has the private key format of OpenSSH, so `ssh-keygen` can change its passphrase.

use ed25519_dalek::SigningKey;
use mmmpm_common::crypto::PublicKey;
use ssh_key::private::KeypairData;
use ssh_key::rand_core::OsRng;
use ssh_key::{Algorithm, LineEnding, PrivateKey};
use std::fs::{self, DirBuilder};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;
use thiserror::Error;

/// Failure to create or read a key file
#[derive(Debug, Error)]
pub enum KeyStoreError {
    #[error("{} already exists. A key is never overwritten, because names that belong to it could be lost", .0.display())]
    Exists(PathBuf),
    #[error("There is no key in {}", .0.display())]
    Missing(PathBuf),
    #[error("Failed to access {}", .path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("{} is not a private key in the format of OpenSSH", .path.display())]
    Format {
        path: PathBuf,
        source: ssh_key::Error,
    },
    #[error("{} is not an Ed25519 key", .0.display())]
    NotEd25519(PathBuf),
    #[error("Wrong passphrase for {}", .0.display())]
    WrongPassphrase(PathBuf),
    #[error("Failed to create a key")]
    Create(#[source] ssh_key::Error),
}

/// Create a key and write it to a new file, encrypted if there is a passphrase.
pub fn create(path: &Path, passphrase: Option<&str>) -> Result<PublicKey, KeyStoreError> {
    let key = PrivateKey::random(&mut OsRng, Algorithm::Ed25519).map_err(KeyStoreError::Create)?;
    let public_key = PublicKey::from(&signing_key(path, &key)?);
    let stored = match passphrase {
        Some(passphrase) => key
            .encrypt(&mut OsRng, passphrase)
            .map_err(KeyStoreError::Create)?,
        None => key,
    };
    let text = stored
        .to_openssh(LineEnding::LF)
        .map_err(KeyStoreError::Create)?;
    write_new(path, text.as_bytes()).map_err(|source| match source.kind() {
        io::ErrorKind::AlreadyExists => KeyStoreError::Exists(path.to_path_buf()),
        _ => KeyStoreError::Io {
            path: path.to_path_buf(),
            source,
        },
    })?;
    Ok(public_key)
}

/// Copy a key file with its passphrase to a new file.
///
/// A file with the same key can exist already, from an earlier attempt.
pub fn copy(from: &Path, to: &Path) -> Result<(), KeyStoreError> {
    let key = public_key(from)?;
    let at = |path: &Path| {
        let path = path.to_path_buf();
        move |source| KeyStoreError::Io { path, source }
    };
    let content = fs::read(from).map_err(at(from))?;
    match write_new(to, &content) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            if public_key(to).is_ok_and(|existing| existing == key) {
                Ok(())
            } else {
                Err(KeyStoreError::Exists(to.to_path_buf()))
            }
        }
        written => written.map_err(at(to)),
    }
}

/// Read the public key, which is not encrypted.
pub fn public_key(path: &Path) -> Result<PublicKey, KeyStoreError> {
    read(path)?
        .public_key()
        .key_data()
        .ed25519()
        .and_then(|key| ed25519_dalek::VerifyingKey::try_from(key).ok())
        .map(PublicKey::from)
        .ok_or_else(|| KeyStoreError::NotEd25519(path.to_path_buf()))
}

/// Read the key for signing. `passphrase` is only called for an encrypted key.
pub fn load<E: From<KeyStoreError>>(
    path: &Path,
    passphrase: impl FnOnce() -> Result<String, E>,
) -> Result<SigningKey, E> {
    let stored = read(path)?;
    let key = if stored.is_encrypted() {
        stored
            .decrypt(passphrase()?)
            .map_err(|_| KeyStoreError::WrongPassphrase(path.to_path_buf()))?
    } else {
        stored
    };
    Ok(signing_key(path, &key)?)
}

fn read(path: &Path) -> Result<PrivateKey, KeyStoreError> {
    let text = fs::read_to_string(path).map_err(|source| match source.kind() {
        io::ErrorKind::NotFound => KeyStoreError::Missing(path.to_path_buf()),
        _ => KeyStoreError::Io {
            path: path.to_path_buf(),
            source,
        },
    })?;
    PrivateKey::from_openssh(text).map_err(|source| KeyStoreError::Format {
        path: path.to_path_buf(),
        source,
    })
}

fn signing_key(path: &Path, key: &PrivateKey) -> Result<SigningKey, KeyStoreError> {
    match key.key_data() {
        KeypairData::Ed25519(pair) => SigningKey::try_from(pair).ok(),
        _ => None,
    }
    .ok_or_else(|| KeyStoreError::NotEd25519(path.to_path_buf()))
}

/// Write a file that must not exist yet. It appears only when its content is complete.
///
/// On Unix, only the user can read it.
fn write_new(path: &Path, content: &[u8]) -> io::Result<()> {
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    create_directory(directory)?;
    let mut file = NamedTempFile::new_in(directory)?;
    file.write_all(content)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path)?;
    Ok(())
}

fn create_directory(path: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_passphrase() -> Result<String, KeyStoreError> {
        panic!("The key is not encrypted")
    }

    #[test]
    fn encrypted_key_needs_its_passphrase() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("keys").join("author");
        let created = create(&path, Some("correct horse")).unwrap();
        assert_eq!(public_key(&path).unwrap(), created);

        let key = load::<KeyStoreError>(&path, || Ok("correct horse".to_string())).unwrap();
        assert_eq!(PublicKey::from(&key), created);
        assert!(matches!(
            load::<KeyStoreError>(&path, || Ok("wrong".to_string())),
            Err(KeyStoreError::WrongPassphrase(_))
        ));
    }

    #[test]
    fn key_without_passphrase_is_read_without_asking() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("author");
        let created = create(&path, None).unwrap();
        assert_eq!(
            PublicKey::from(&load(&path, no_passphrase).unwrap()),
            created
        );
    }

    #[test]
    fn existing_file_is_kept() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("author");
        let created = create(&path, None).unwrap();
        assert!(matches!(create(&path, None), Err(KeyStoreError::Exists(_))));
        assert_eq!(public_key(&path).unwrap(), created);
        // No temporary file is left behind.
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn copy_keeps_other_keys() {
        let directory = tempfile::tempdir().unwrap();
        let path = |name: &str| directory.path().join(name);
        let created = create(&path("author"), Some("correct horse")).unwrap();
        // Repeating the copy is fine.
        copy(&path("author"), &path("copy")).unwrap();
        copy(&path("author"), &path("copy")).unwrap();
        let key = load::<KeyStoreError>(&path("copy"), || Ok("correct horse".to_string()));
        assert_eq!(PublicKey::from(&key.unwrap()), created);

        let other = create(&path("other"), None).unwrap();
        assert!(matches!(
            copy(&path("author"), &path("other")),
            Err(KeyStoreError::Exists(_))
        ));
        assert_eq!(public_key(&path("other")).unwrap(), other);
        // The new key replaces the old one like this, on every system.
        fs::rename(path("other"), path("author")).unwrap();
        assert_eq!(public_key(&path("author")).unwrap(), other);
    }

    #[test]
    fn missing_and_broken_files_are_told_apart() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("author");
        assert!(matches!(public_key(&path), Err(KeyStoreError::Missing(_))));
        fs::write(&path, "not a key").unwrap();
        assert!(matches!(
            public_key(&path),
            Err(KeyStoreError::Format { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn only_the_user_can_read_the_key() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("keys").join("author");
        create(&path, None).unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
    }
}
