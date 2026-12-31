# Protocol & API Specification

This document collects API proposals, data formats, signatures, verification rules, and storage model for mmmpm.

## Core Data Model (Concepts)

### Work / Release (author-signed)
- Work ID: (registry, work_name). The name record of the registry lists the keys of the author.
- Release: immutable object addressed by `release_digest` (sha256 of the signed payload bytes).
- Release includes:
	- version (semver-like)
	- dependencies
	- blob references (tarball/assets)
	- author signature over release payload

### Label (label-signed)
- Label Identity: label_pubkey (or its fingerprint)
- Label **State**: immutable, append-only; each new state references previous state digest.
- Label Release (curation manifest): immutable object addressed by digest
	- list of entries referencing works (by Work ID and version range and/or fixed release digest)
	- ordering, roles, notes, title, issued_at
	- label signature

### Trust / Ownership / Users
- The real authority is the label root key set. User accounts are convenience.
- MVP: keep user model minimal; accept signed updates from label root key(s).
- Later: add roles (Owner/Maintainer/Editor/Billing) tied to user accounts.

### Package names
- Users write short names in `mmmpm.toml` and in mimium code. A name never contains the author key.
- In mimium code, hyphens become underscores (`my-synth` is `my_synth`).
- One project uses one package per name, because mimium separates packages by module name only.
- In a registry, a name belongs to the first person who publishes it. A chain of signed name records lists the keys of the owner, and `mmmpm.lock` pins the owner. See [ADR-0005](../adr/0005-package-name-ownership.md).

### Git dependencies
- A dependency is the package at the root of a repository: `{ git = "<url>", tag = "<tag>" }` or `{ git = "<url>", rev = "<commit>" }`. Exactly one of `tag` and `rev` is required, and `rev` is a full hash. Branches are not accepted, because they move by design.
- `mmmpm.lock` records the commit. A tag is looked up only when the lock has no commit for the same URL and tag. If dependencies select one commit in different ways, such as by two tags, the lock keeps all of them in `other_sources`. `mmmpm update` looks up the tags again.
- The URL cannot be a relative path, because the lock file and the cache identify a repository by its URL. Use a `path` dependency instead.
- A `path` dependency inside a git package has to stay in the repository. It is locked with the same commit and its `subdirectory`.
- One commit is downloaded per package, without the history, to `~/.mmmpm/cache/git/<repository>/<commit>`.

This follows [Cargo](https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html#specifying-dependencies-from-git-repositories), which also records the commit in its lock file. Cargo additionally accepts branches and short hashes.

### Registry dependencies
- A dependency is a version requirement: `my-synth = "^1.0"`. A project has one version of each package, so all requirements for a name have to agree. The client takes the locked version if it fits, and otherwise the newest one. It tries older versions if the newest ones conflict, also with a local or git package of the project. Yanked versions are only used if they are locked.
- A project uses one registry, whose URL is in `mmmpm.lock`: `source = "registry+<url>"`. The URL cannot contain a user name or a password. For the first package, the order is `--registry`, `MMMPM_REGISTRY`, and the default. A policy for several registries is the subject of ADR-0004.
- The lock file has the digest of each `release` and of the name record that is its `owner`. A locked release is checked only against its digest. For another version, the chain of name records has to contain the locked owner without a later `reset`.
- The client resolves with the signed dependencies of a release, not with the manifest in its archive.
- A package is stored in `~/.mmmpm/cache/registry/<release digest>`. If all locked packages are there, no network access is needed.
- If a release has a `mimium_req`, the version that `mimium-cli --version` prints has to satisfy it. Other versions of the package are not selected, and if the locked release does not match, the client stops. The same requirement in the manifest of the project, or of a local or git package, is an error if it does not match. A pre-release of mimium counts as its release, unless the requirement names a pre-release. If mimium is not installed, the client does not check this. But an executable in `MMMPM_MIMIUM_CLI` has to exist.
- If a release has plugins, one has to match the target triple for which mmmpm was built, and the ABI that `mimium-cli --print-plugin-abi` prints. Other versions are not selected. If the locked release has no such plugin, the client stops.
- A plugin is stored in `~/.mmmpm/cache/plugins/<digest>.<extension>`. `mmmpm play` creates a directory with links to the plugins of the project, named `libmimium_pkg<number>_<module name>`, in `~/.mmmpm/cache/plugin-sets`, and passes it to mimium with `--plugin-dir`.
- An archive can contain only regular files with valid paths, and at most 512 MiB when unpacked.

## Label History

A label is not one mutable row. It is a chain of immutable states:
- State_0 (initial): has root keys, metadata, latest_label_release pointer
- State_1 (updated): references prev_state_digest, changes keys/metadata/pointers
- ...
Clients can fetch `label/latest` pointer -> State_N, and verify any old state by digest. This is Git-like: immutable commits, hash-linked, signed by authorized keys.

## Storage Model

### DB (PostgreSQL): index + search + relations
Store:
- works, releases (metadata, signatures, digests)
- labels, label_states, label_releases, label_entries
Do NOT store large blobs inside DB.

### Blob Store (local directory or S3-compatible service): content-addressed
- Objects stored at keys like: `sha256/<digest>`
- The server sends the files, or redirects to a public URL of the storage. See [ADR-0003](../adr/0003-artifact-storage.md).
- Client verifies sha256 after download.

## API Protocol (MVP)

Base path: `/v1`

### Public read endpoints
- `GET /v1/works/{name}` → list of releases (version, release_digest, created_at, yanked, last_yank) + digest of the latest name record
- `GET /v1/works/{name}/records` → chain of name records with their signatures
- `GET /v1/releases/{release_digest}` → full release payload + author signature
- `GET /v1/blobs/{digest}` → content of a file, or a redirect (307) to it
- `GET /v1/limits` → size limits of the registry in bytes: `package` for the archive, `release` for all files of a release
- `GET /v1/keys/{key}` → `{ "confirmed": true, "agreed": true }`: whether the key can register names, whether its owner agreed to the policy, and `policy`, the digest of the current text, if there is one
- `GET /confirm?key={key}&signature={signature}` → page on which a person confirms a key and agrees to the policy in the browser (without `/v1`)
- `GET /policy` → policy of the registry as a page (without `/v1`)
- `GET /v1/labels/{label_pubkey}` → label profile + latest_state_digest
- `GET /v1/label-states/{state_digest}` → label state payload + signature + prev_state_digest
- `GET /v1/label-releases/{label_release_digest}` → label release (curation manifest) + label signature
- `GET /v1/search?q=...&type=work|label|release` → minimal results

### Write endpoints (MVP: signed payload submission)
All write endpoints accept payload + signature; server verifies against registered keysets.

A new payload is answered with 201 and `{ "digest": ... }`. Publishing the same payload again changes nothing and is answered with 200, so a client can safely repeat a request.

- `POST /v1/publish/name-record` → `Envelope` of a NameRecordPayload (claims a name, or rotates its keys)
- `POST /v1/publish/release` → `multipart/form-data` with the part `envelope` (`Envelope` of a ReleasePayload) first, then one part with the content of each artifact, named by its digest. Equal files have one part
- `POST /v1/publish/yank` → `Envelope` of a YankPayload
- `POST /v1/publish/label-state` → `Envelope` of a LabelStatePayload
- `POST /v1/publish/label-release` → `Envelope` of a LabelReleasePayload

An error has the form `{ "code": "name_taken", "message": "..." }`:

| Status | Meaning |
|---|---|
| 400 | The request cannot be read |
| 403 | A name record with `reset`, which only the operator can add, without an endpoint (`reset_forbidden`), a name that the operator blocked (`name_blocked`), or a new name with a key that nobody confirmed (`key_not_confirmed`), a key whose owner did not agree to the policy (`policy_not_agreed`), or an address of the page for the confirmation that the owner of the key did not sign (`invalid_confirmation`) |
| 404 | The name or the release is not registered |
| 408 | The upload stopped or was too slow (`too_slow`) |
| 409 | The name has an owner (`name_taken`), the version exists (`version_exists`), or the name record or the yank statement is not the latest one (`name_record_not_latest`, `yank_not_latest`) |
| 410 | The operator removed the release. The message has the reason |
| 413 | The signed sizes exceed the limits of the registry, or the package has too many files in total (`package_full`) |
| 422 | The content or a signature is not valid, or the files are not those of the release |
| 429 | Too many requests (`rate_limited`, with the header `Retry-After` in seconds), or too many releases at the same time (`too_many_uploads`) |
| 502 | The answer of Turnstile could not be checked (`confirmation_failed`) |
| 503 | The operator paused the registry (`paused`). The message has the reason |
| 507 | The registry has no space for more files (`registry_full`) |

The endpoints for name records, releases, yank statements and files are implemented.

Security notes:
- MVP can require an API token for publish endpoints, but correctness must rely on signature verification.
- Reads should be cacheable (ETag). Any digest-addressed resource should be immutable and long-cache.

## Payload Formats (MVP JSON)

Every payload is signed and transmitted in a DSSE envelope, as decided in [ADR-0001](../adr/0001-signed-payloads.md). An envelope has at most 256 KiB and 16 signatures, and a name record at most 16 keys. A version has at most 128 characters, and a package name at most 251, because mimium loads the package from the file `<module name>.mmm` and common file systems limit a file name to 255 bytes. The signature covers the exact payload bytes, and a digest is the SHA-256 of these bytes.

### NameRecordPayload (owner-signed)
- `schema_version: "name/v1"`
- `registry: "https://registry.mimium.org"`
- `name: "my-synth"`
- `keys: [pubkey]`
- `previous?: digest`
- `reset?: true` (new owner set by the registry after all keys were lost)
- `created_at: RFC3339`

### ReleasePayload (author-signed)
Fields (draft):
- `schema_version: "release/v1"`
- `name: "my-synth"`
- `name_record: digest` (record whose key signs the release)
- `version: "1.2.3"`
- `created_at: RFC3339`
- `mimium_req?: ">=4.1"` (versions of mimium with which the package works)
- `dependencies: [ { name, version_req } ]` (in the same registry)
- `artifacts: [ { kind, digest, size, media_type, path?, target?, abi? } ]`, where `kind` is `"package"` for the archive of the package (exactly one), `"asset"` for a file beside it, or `"plugin"` for a native plugin ([ADR-0007](../adr/0007-native-plugins.md)). An asset has a `path` in the package, and a plugin has a `target` and an `abi`. The registry tells where to download a digest, so the location can change without a new signature.
- `metadata: { title?, authors, license, samples_license?, url?, ai? }`. `authors` lists the names of the people and generative models that made the package. It has at least one name, and the order has no meaning. `samples_license` is the license of the samples, if it differs from `license`. `ai: { code?, samples? }` lists the generative models that wrote code or made samples; an empty list means none, and a missing field means that the authors do not say. See [ADR-0011](../adr/0011-credits.md). Unknown fields are allowed here only, so more can follow, such as `bpm`.

The archive is a tar file compressed with gzip. Its paths are relative to the root of the package, which contains `mmmpm.toml`. Paths in the archive and of assets use `/`, stay inside of the package, contain only characters and names that every system allows ([Windows reserves some names](https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file)), and differ by more than case. A file cannot have the path of a directory.

A release has only dependencies from the same registry. Packages with `path` or `git` dependencies cannot be published.

### YankPayload (owner-signed)
- `schema_version: "yank/v1"`
- `name: "my-synth"`
- `name_record: digest` (latest record, whose key signs the statement)
- `release: digest`
- `yanked: bool` (`false` allows the release again)
- `previous?: digest` (previous statement about the release, `last_yank` in the list of releases)
- `created_at: RFC3339`

### ConfirmationRequest (signed by the owner of a key)
- `schema_version`: `"confirmation-request/v1"`
- `registry`: URL of the registry
- `key`: public key
- `policy`: digest of the current policy, or `null`

It is not transmitted. Both sides write it as JSON without spaces, with the fields in this order. The address of the page for the confirmation has only the signature, as URL-safe base64.

### LabelReleasePayload (label-signed curation)
- `schema_version: "label_release/v1"`
- `label_pubkey`
- `title`
- `issued_at`
- `entries: [ LabelEntry ]`
- `notes?`
- `prev_label_release_digest?` (optional; sometimes useful)
LabelEntry:
- `name` (in the registry of the label)
- `version_req?` OR `release_digest?` (allow both but at least one)
- `role: "primary" | "compilation" | "reissue" | ...`
- `position: int`
- `note?`

### LabelStatePayload (label-signed state)
- `schema_version: "label_state/v1"`
- `label_pubkey`
- `state_digest_prev?`
- `issued_at`
- `label_profile: { name, description, links[] }`
- `policy: { root_keys: [pubkey], threshold: 1..n, update_delay_seconds? }`
- `pointers: { latest_label_release_digest?, ... }`

## Signature Verification Rules

### Works
- Verify author_signature over ReleasePayload
- The signing key has to be in the name record that the release refers to, and that record in the chain of the name
- Server indexes only if signature is valid and the name record is the latest one
- All dependencies have to be registered. Otherwise someone else could register the missing name later
- A version is published once. Build metadata does not make a new version: `1.0.0+a` and `1.0.0+b` are the same

### Labels
- Verify label signature over LabelStatePayload / LabelReleasePayload
- Authorization for updates:
	- label state updates must be signed by a key in current policy root_keys AND satisfy threshold
	- for MVP (threshold=1), single signature is enough
- For label history:
	- label state chain must be consistent (prev pointer)
	- client can choose to require contiguous chain or accept state-by-state verification

## Database Schema (MVP draft)

Defined by the SeaORM migrations in `migration/`. The server applies them when it starts. The tables for names and releases exist, the others are a draft.

Tables (high-level):
- `works(id, name UNIQUE, module_name UNIQUE, blocked_reason, created_at)`
- `name_records(digest PK, work_id FK, position, payload, signatures, created_at)`, where `(work_id, position)` is unique and the highest position is the latest record
- `yanks(digest PK, release FK, payload, signatures, created_at)`
- `release_files(release FK, file, size)`. The rows of a removed release stay until its files are deleted
- `releases(digest PK, work_id FK, version, version_key, payload, signatures, yanked, last_yank, removed_at, removed_reason, created_at)`, where `version_key` is the version without build metadata and `(work_id, version_key)` is unique
- `confirmed_keys(key PK, created_at)`
- `policies(digest PK, text, created_at)`, with every text to which someone agreed
- `agreements(key, version, policy FK, signature, created_at)`, where `(key, version)` is the primary key
- `pauses(id PK, reason, created_at)`, with at most one row
- `labels(pubkey PK, created_at)`
- `label_states(digest PK, label_pubkey FK, prev_digest, payload, signatures, issued_at)`
- `label_releases(digest PK, label_pubkey FK, payload, signatures, issued_at)`
- `label_release_entries(id PK, label_release_digest FK, work_name, version_req, release_digest, role, position, note)`

Indexes:
- label_states(label_pubkey, issued_at desc)
- label_releases(label_pubkey, issued_at desc)
- full text / tags (optional later)

## Client CLI (MVP behavior)

Binary: `mmmpm`

Commands:
- `mmmpm init <package-name>`
- `mmmpm add <package-name> --path <directory>`
- `mmmpm add <package-name> --git <url> (--tag <tag> | --rev <commit>)`
- `mmmpm add <package-name> [<version requirement>] [--registry <url>]`
- `mmmpm install [--registry <url>]` (dependencies of the current project)
- `mmmpm update [<package-name>...]` (newer versions within the requirements, and moved git tags)
- `mmmpm play [file] [-- <mimium-cli options>]`
- `mmmpm mimium install [<version>]` (newest version without an argument)
- `mmmpm publish [--registry <url>] [--dry-run]`
- `mmmpm yank <package-name> <version> [--undo] [--registry <url>]`
- `mmmpm key new | show | remember | forget`
- `mmmpm key list <package-name> [--registry <url>]`
- `mmmpm key add | remove <package-name> <public-key> [--registry <url>]`
- `mmmpm key rotate <package-name>... [--from <key-file>] [--no-passphrase] [--registry <url>]`
- `mmmpm key request-reset <package-name> [--registry <url>]`
- `add`, `install`, `update` and `play` accept `--allow-plugins`, which allows native plugins without a question

Planned:
- `mmmpm verify <release-digest | label-release-digest | label-state-digest>`
- `mmmpm label add <label-pubkey> [--registry <url>]` (trust/pin)
- `mmmpm label list`
- `mmmpm label fetch <label-pubkey> [--at <state-digest>]`
- `mmmpm label install <label-pubkey> [--release <digest> | --latest]`

Behavior:
- Fetch metadata
- Verify signatures
- Resolve dependencies
- Download blobs
- Verify sha256
- Store in local cache (`~/.mmmpm/cache/...`)
