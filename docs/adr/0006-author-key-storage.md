# ADR-0006: Storage of author keys

- Status: Accepted
- Date: 2026-12-27

## Context

The Ed25519 key of an author signs releases and name records. A lost key means that the name needs a reset by the registry, and a stolen key can publish in the name of the author ([ADR-0005](0005-package-name-ownership.md)). mmmpm runs on macOS, Linux and Windows, and also without a desktop, such as over SSH or in CI.

## Decision

Store the key in `~/.mmmpm/keys/author`, in the private key format of OpenSSH.

- The file is encrypted with a passphrase. Storing it unencrypted needs the explicit option `--no-passphrase`.
- On Unix, only the user can read the file. On Windows, it has the permissions of the home directory.
- mmmpm never overwrites a key without a copy. `mmmpm key rotate` first copies the old key to `author.old-<first digits of the key>`.
- The keychain of the operating system can keep the passphrase, but never the key. `mmmpm key new` asks whether to use it, because other programs of the user may then get the passphrase. Without a keychain, mmmpm asks for the passphrase. `mmmpm key remember` and `mmmpm key forget` store and remove it later.
- `MMMPM_KEY_FILE` and `MMMPM_KEY_PASSPHRASE` replace the path and the prompt.

## Alternatives

- **Key itself in the keychain of the operating system:** needs no extra passphrase, and [Cargo recommends it for registry tokens](https://doc.rust-lang.org/cargo/reference/registry-authentication.html). A token can be issued again, but this key cannot, and a copy for backup is harder to get out of a keychain. Linux also needs a running service for it.
- **Key in the user's `~/.ssh`:** saves a file, but joins two purposes in one key, so replacing one means replacing both.
- **Own file format:** has no advantage over a format that `ssh-keygen` can read and re-encrypt.

## Consequences

- Signing asks for the passphrase each time, unless the keychain keeps it.
- Users have to make their own backup. `mmmpm key new` says so.
