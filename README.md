# Music Package Registry Monorepo — Agent Spec (Draft)

## 0. Purpose

Build an OSS-friendly package registry + client for a music programming language mimium(https://mimium.org).
Core concept:
- Works (packages/releases) are authored and signed by creators.
- Labels are **signed curations**: a label publishes *label releases* (manifests) that reference works.
- The system supports multiple registries and mirrors. Clients verify signatures; trust is anchored by keys.

Non-goals (for MVP):
- Strong DRM. Leakage of download keys is acceptable (same as typical platforms).
- Blockchain / global consensus. We only need append-only, signed history per label.

## 1. Monorepo Layout

```

repo/
Cargo.toml                # workspace
crates/
common/                 # shared types + crypto helpers + serialization
server/                 # Actix-web registry server
client/                 # CLI client (install, verify, label commands)
signer/                 # optional: local signing helper (device keys, keychain)
docs/
spec/                   # protocol & data formats
adr/                    # architecture decision records
ops/                    # deployment notes
migrations/               # sqlx migrations
docker/
compose.yml      # postgres + minio + server (dev)
scripts/
dev.sh
fmt.sh
lint.sh
seed_dev_data.sh

```

## 2. Tech Stack (MVP)

### Server
- Rust stable
- Actix-web
- SQLx + PostgreSQL
- Object storage: S3-compatible (MinIO in dev)
- Auth: Session for UI later; for MVP, API uses signed payloads + optional bearer token for write ops.

### Client
- Rust CLI (clap)
- Fetch metadata via HTTP
- Verify signatures offline
- Download blobs and verify digests

### Crypto / Encoding
- Signatures: Ed25519
- Digests: SHA-256
- Payload encoding: JSON for MVP (optionally CBOR later)
- Canonicalization: use deterministic serialization (e.g., `serde_json::to_vec` with stable ordering policy OR define a canonical JSON scheme). Prefer CBOR for canonicality if easy.

## 3. Core Data Model (Concepts)

### 3.1 Work / Release (author-signed)
- Work ID: (author_pubkey, work_name)
- Release: immutable object addressed by `release_digest` (sha256 of canonical bytes).
- Release includes:
  - version (semver-like)
  - dependencies
  - blob references (tarball/assets)
  - author signature over release payload

### 3.2 Label (label-signed)
- Label Identity: label_pubkey (or its fingerprint)
- Label **State**: immutable, append-only; each new state references previous state digest.
- Label Release (curation manifest): immutable object addressed by digest
  - list of entries referencing works (by Work ID and version range and/or fixed release digest)
  - ordering, roles, notes, title, issued_at
  - label signature

### 3.3 Trust / Ownership / Users
- The *real* authority is the label root key set. User accounts are convenience.
- MVP: keep user model minimal; accept signed updates from label root key(s).
- Later: add roles (Owner/Maintainer/Editor/Billing) tied to user accounts.

## 4. "Label History" (Explain for implementers)

A label is not one mutable row. It is a chain of immutable states:
- State_0 (initial): has root keys, metadata, latest_label_release pointer
- State_1 (updated): references prev_state_digest, changes keys/metadata/pointers
- ...
Clients can:
- fetch `label/latest` pointer -> State_N
- fetch and verify any old state by digest

This is Git-like: immutable commits, hash-linked, signed by authorized keys.

## 5. Storage Model (Where things live)

### 5.1 DB (PostgreSQL): index + search + relations
Store:
- works, releases (metadata, signatures, digests)
- labels, label_states, label_releases, label_entries
- blobs (digest, size, media_type, storage_url)
Do NOT store large blobs inside DB.

### 5.2 Blob Store (S3/MinIO): content-addressed
- Objects stored at keys like: `sha256/<digest>`
- Server returns signed URLs or public URLs depending on policy.
- Client verifies sha256 after download.

## 6. API Protocol (MVP)

Base path: `/v1`

### 6.1 Public read endpoints
- `GET /v1/works/{author_pubkey}/{name}`
  - returns: list of releases (version, release_digest, created_at)
- `GET /v1/releases/{release_digest}`
  - returns: full release payload + author signature
- `GET /v1/labels/{label_pubkey}`
  - returns: label profile + latest_state_digest
- `GET /v1/label-states/{state_digest}`
  - returns: label state payload + signature + prev_state_digest
- `GET /v1/label-releases/{label_release_digest}`
  - returns: label release (curation manifest) + label signature
- `GET /v1/search?q=...&type=work|label|release`
  - returns: minimal results

### 6.2 Write endpoints (MVP: signed payload submission)
All write endpoints accept payload + signature; server verifies against registered keysets.

- `POST /v1/publish/release`
  - body: `ReleaseEnvelope { release_payload, author_signature }`
- `POST /v1/publish/label-state`
  - body: `LabelStateEnvelope { label_state_payload, label_signature }`
- `POST /v1/publish/label-release`
  - body: `LabelReleaseEnvelope { label_release_payload, label_signature }`
- `POST /v1/blobs/initiate`
  - returns: pre-signed upload URL(s) for MinIO/S3 (optional in MVP; can allow direct upload later)

Security notes:
- MVP can require an API token for publish endpoints, but correctness must rely on signature verification.
- Reads should be cacheable (ETag). Any digest-addressed resource should be immutable and long-cache.

## 7. Canonical Payload Formats (MVP JSON)

### 7.1 ReleasePayload (author-signed)
Fields (draft):
- `schema_version: "release/v1"`
- `work: { author_pubkey, name }`
- `version: "1.2.3"`
- `created_at: RFC3339`
- `dependencies: [ { work: {author_pubkey, name}, version_req } ]`
- `artifacts: [ { kind, digest, size, media_type, urls[]? } ]`
- `metadata: { title?, description?, tags?, bpm?, duration?, demo_urls? }`
Signature covers the canonical bytes of ReleasePayload.

### 7.2 LabelReleasePayload (label-signed curation)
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

### 7.3 LabelStatePayload (label-signed state)
- `schema_version: "label_state/v1"`
- `label_pubkey`
- `state_digest_prev?`
- `issued_at`
- `label_profile: { name, description, links[] }`
- `policy: { root_keys: [pubkey], threshold: 1..n, update_delay_seconds? }`
- `pointers: { latest_label_release_digest?, ... }`

## 8. Signature Verification Rules

### 8.1 Works
- Verify author_signature over ReleasePayload
- Work ID is derived from payload.work
- Server indexes only if signature is valid

### 8.2 Labels
- Verify label signature over LabelStatePayload / LabelReleasePayload
- Authorization for updates:
  - label state updates must be signed by a key in current policy root_keys AND satisfy threshold
  - for MVP (threshold=1), single signature is enough
- For label history:
  - label state chain must be consistent (prev pointer)
  - client can choose to require contiguous chain or accept state-by-state verification

## 9. Database Schema (MVP draft)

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

## 10. Client CLI (MVP)

Binary: `mmmpm` (placeholder name)

Commands:
- `mmmpm init <package-name>`
- `mmmpm install <work-ref> [--version <req>] [--registry <url>]`
- `mmmpm verify <release-digest | label-release-digest | label-state-digest>`
- `mmmpm label add <label-pubkey> [--registry <url>]`  (trust/pin)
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

## 11. Development Workflow

### Local services
- Postgres: `docker compose`
- MinIO: `docker compose`
- Server: `cargo run -p server`
- Client: `cargo run -p client -- <args>`

### Migrations
- `sqlx migrate run`

### Formatting/Lint
- `cargo fmt`
- `cargo clippy --workspace --all-targets -D warnings`

### Seed Data
- `scripts/seed_dev_data.sh`
  - generate dev keys
  - publish sample work releases
  - publish sample label releases and label state chain

## 12. Milestones

### M0 (scaffolding)
- workspace compiles
- docker-compose for postgres+minio
- basic server health endpoint

### M1 (read-only registry)
- implement read endpoints for works/releases/labels/label-states/label-releases
- store & query in postgres

### M2 (publish with signature verification)
- implement POST publish endpoints
- implement signature verification in `crates/common`
- implement label state policy (threshold=1)

### M3 (client install & verify)
- client fetch/verify/dl/sha verify
- local cache

### M4 (label UX)
- trust store for label pubkeys
- `label install --latest`

### M5 (hardening)
- caching headers (ETag)
- basic rate limiting
- audit logs of publish events

## 13. ADRs to write (docs/adr)
- ADR-0001: Canonical serialization strategy (JSON vs CBOR)
- ADR-0002: Label state chain model and verification strictness
- ADR-0003: Blob storage addressing and upload strategy
- ADR-0004: Multi-registry resolution policy in client

## 14. Open Questions (defer, but document)
- Multi-sig threshold support (2-of-3) and key rotation UX
- User accounts and web UI
- Payment service integration and license certificates
- OCI adoption as transport layer


