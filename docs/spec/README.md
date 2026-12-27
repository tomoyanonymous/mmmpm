# Protocol & API Specification

This document collects API proposals, data formats, canonical serialization, verification rules, and storage model for mmmpm.

## Core Data Model (Concepts)

### Work / Release (author-signed)
- Work ID: (author_pubkey, work_name)
- Release: immutable object addressed by `release_digest` (sha256 of canonical bytes).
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
- How a registry maps a short name to a Work ID is undecided.

### Git dependencies
- A dependency is the package at the root of a repository: `{ git = "<url>", tag = "<tag>" }` or `{ git = "<url>", rev = "<commit>" }`. Exactly one of `tag` and `rev` is required, and `rev` is a full hash. Branches are not accepted, because they move by design.
- `mmmpm.lock` records the commit. A tag is looked up only when the lock has no commit for the same URL and tag. If dependencies select one commit in different ways, such as by two tags, the lock keeps all of them in `other_sources`.
- The URL cannot be a relative path, because the lock file and the cache identify a repository by its URL. Use a `path` dependency instead.
- A `path` dependency inside a git package has to stay in the repository. It is locked with the same commit and its `subdirectory`.
- One commit is downloaded per package, without the history, to `~/.mmmpm/cache/git/<repository>/<commit>`.

This follows [Cargo](https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html#specifying-dependencies-from-git-repositories), which also records the commit in its lock file. Cargo additionally accepts branches and short hashes.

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
- blobs (digest, size, media_type, storage_url)
Do NOT store large blobs inside DB.

### Blob Store (S3/MinIO): content-addressed
- Objects stored at keys like: `sha256/<digest>`
- Server returns signed URLs or public URLs depending on policy.
- Client verifies sha256 after download.

## API Protocol (MVP)

Base path: `/v1`

### Public read endpoints
- `GET /v1/works/{author_pubkey}/{name}` → list of releases (version, release_digest, created_at)
- `GET /v1/releases/{release_digest}` → full release payload + author signature
- `GET /v1/labels/{label_pubkey}` → label profile + latest_state_digest
- `GET /v1/label-states/{state_digest}` → label state payload + signature + prev_state_digest
- `GET /v1/label-releases/{label_release_digest}` → label release (curation manifest) + label signature
- `GET /v1/search?q=...&type=work|label|release` → minimal results

### Write endpoints (MVP: signed payload submission)
All write endpoints accept payload + signature; server verifies against registered keysets.

- `POST /v1/publish/release` → `ReleaseEnvelope { release_payload, author_signature }`
- `POST /v1/publish/label-state` → `LabelStateEnvelope { label_state_payload, label_signature }`
- `POST /v1/publish/label-release` → `LabelReleaseEnvelope { label_release_payload, label_signature }`
- `POST /v1/blobs/initiate` → pre-signed upload URL(s) for MinIO/S3 (optional in MVP)

Security notes:
- MVP can require an API token for publish endpoints, but correctness must rely on signature verification.
- Reads should be cacheable (ETag). Any digest-addressed resource should be immutable and long-cache.

## Canonical Payload Formats (MVP JSON)

### ReleasePayload (author-signed)
Fields (draft):
- `schema_version: "release/v1"`
- `work: { author_pubkey, name }`
- `version: "1.2.3"`
- `created_at: RFC3339`
- `dependencies: [ { work: {author_pubkey, name}, version_req } ]`
- `artifacts: [ { kind, digest, size, media_type, urls[]? } ]`
- `metadata: { title?, description?, tags?, bpm?, duration?, demo_urls? }`
Signature covers the canonical bytes of ReleasePayload.

### LabelReleasePayload (label-signed curation)
- `schema_version: "label_release/v1"`
- `label_pubkey`
- `title`
- `issued_at`
- `entries: [ LabelEntry ]`
- `notes?`
- `prev_label_release_digest?` (optional; sometimes useful)
LabelEntry:
- `work: { author_pubkey, name }`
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
- Work ID is derived from payload.work
- Server indexes only if signature is valid

### Labels
- Verify label signature over LabelStatePayload / LabelReleasePayload
- Authorization for updates:
	- label state updates must be signed by a key in current policy root_keys AND satisfy threshold
	- for MVP (threshold=1), single signature is enough
- For label history:
	- label state chain must be consistent (prev pointer)
	- client can choose to require contiguous chain or accept state-by-state verification

## Database Schema (MVP draft)

Use SQLx migrations.

Tables (high-level):
- `works(id, author_pubkey, name, created_at, UNIQUE(author_pubkey, name))`
- `releases(digest PK, work_id FK, version, payload_json, author_signature, created_at)`
- `labels(pubkey PK, created_at)`
- `label_states(digest PK, label_pubkey FK, prev_digest, payload_json, signature, issued_at)`
- `label_releases(digest PK, label_pubkey FK, payload_json, signature, issued_at)`
- `label_release_entries(id PK, label_release_digest FK, author_pubkey, work_name, version_req, release_digest, role, position, note)`
- `blobs(digest PK, size, media_type, storage_key, created_at)`

Indexes:
- releases(work_id, version)
- label_states(label_pubkey, issued_at desc)
- label_releases(label_pubkey, issued_at desc)
- full text / tags (optional later)

## Client CLI (MVP behavior)

Binary: `mmmpm`

Commands:
- `mmmpm init <package-name>`
- `mmmpm add <package-name> --path <directory>`
- `mmmpm add <package-name> --git <url> (--tag <tag> | --rev <commit>)`
- `mmmpm install` (dependencies of the current project)
- `mmmpm play [file] [-- <mimium-cli options>]`
- `mmmpm install <work-ref> [--version <req>] [--registry <url>]`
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
