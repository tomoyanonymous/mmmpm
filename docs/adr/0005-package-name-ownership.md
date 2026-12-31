# ADR-0005: Package name ownership

- Status: Accepted
- Date: 2026-12-27

## Context

Users write short names such as `my-synth`, but the authority over a package is its author's key. Something has to connect the two.

mimium separates functions by module name only, so a project cannot load two packages with the same name. Names therefore have to be unique among all packages that can depend on each other.

## Decision

The first person who publishes a name in a registry owns it there. [crates.io allocates names in the same way](https://doc.rust-lang.org/cargo/reference/publishing.html).

### Names

- The rules of `validate_package_name` apply, so keywords and standard library modules of mimium cannot be registered.
- Names with the same mimium module name count as one name. If `my-synth` exists, `my_synth` cannot be registered.
- A name is never given to someone else after its releases are yanked.

### Name records

The owner of a name is a chain of signed records, like the states of a label:

| Field | Meaning |
|---|---|
| `registry` | Registry to which the record belongs |
| `name` | Package name |
| `keys` | Ed25519 public keys that may publish releases and sign the next record |
| `previous` | Digest of the previous record, absent in the first one |
| `reset` | Set only by the registry operator after all keys were lost |

- The first record is signed by one of its own keys.
- **Rotation:** a new record needs a signature by a key of the previous record and by a key of the new one. This follows the [root rotation of TUF](https://theupdateframework.github.io/specification/latest/), and proves that the new key is in use.
- **Release:** a release names the record under which it is published and is signed by a key of that record. The registry only accepts new releases under the latest record. Older releases stay valid after a rotation.

### Client

- On first use, the client checks the chain from its first record and writes the digest of the latest record to `mmmpm.lock` as `owner`.
- Later, the latest record has to be the pinned one or continue its chain. Anything else is an error.
- The lock file also has the SHA-256 of the release payload, so an install from the lock file does not depend on the name records.

### Commands

- `mmmpm key add` and `mmmpm key remove` change the other keys of a name, signed by the current key of the author. They refuse to remove that key itself, so that a name does not lose its last key by mistake.
- `mmmpm key rotate` replaces the key of the author in all packages that are given, with one record for each, signed by the old and the new key. The registry cannot list the packages of a key, so the author names them. Other keys of a package stay, with a warning, because a thief may have added one.
- The new key becomes the current one only after all records are stored. Until then it is in a file of its own, so that repeating the command after an interruption continues with it. If the registry refuses some of the records, the new key still becomes the current one, because the other packages need it. The old key file is kept under another name, for packages that still belong to it.

### Lost keys

If all keys of a name are lost, nobody can sign the next record. The registry operator can then publish a record with a new owner, marked with `reset`. Clients that pinned the earlier owner stop with an error that explains the reset, and continue only after the user accepts the new owner explicitly.

## Alternatives

- **Labels define names:** avoids one global namespace, but nothing can be installed without a label, and two labels can use one name for different packages. mimium cannot load both.
- **Users write the author key and an alias:** needs the least trust in the registry, but the manifest becomes long, and the names chosen in dependencies can collide.

Labels can still recommend packages on top of this decision.

## Consequences

- On first use, a client trusts the registry to name the right owner. A public, append-only log, like the [checksum database of Go](https://go.dev/ref/mod#checksum-database), could reduce this trust later.
- Names can be taken without being used. Each registry has its own [policy](0010-registry-policies.md) for that. The one of [registry.mimium.org](../../policies/registry.mimium.org.txt) forbids it.
- A stolen key can publish until its owner rotates it.
- The same name can have different owners in different registries. How a client chooses a registry is the subject of ADR-0004.
