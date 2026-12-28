# ADR-0003: Storage and upload of artifacts

- Status: Proposed
- Date: 2026-12-28

## Context

A release names its files, such as the package archive, by their SHA-256 digest and size. The registry has to receive these files, keep them, and hand them out. The server currently accepts a release without its files. Because a version can be published only once, such a release would be broken forever.

Packages of mimium are mostly small source files, but an asset can be a recording of many megabytes.

## Decision

### Addressing

Every file is stored under `sha256/<hex digest>`, and never changes. Equal files are stored once. The database does not contain files.

### Upload

A release and its files are published in one request. `POST /v1/publish/release` takes `multipart/form-data`: first the envelope, then one part for each artifact, named by its digest.

1. The server verifies the envelope, before it reads any file. Only the owner of a name can therefore upload.
2. It writes each file to a temporary place while computing the digest, and stops when the file is larger than the signed size.
3. If all files match, it moves them to the storage.
4. It adds the release to the database in one transaction, and checks the owner and the version again there.

A release is visible only after all its files are stored. If the server stops between steps 3 and 4, unused files remain. They do no harm, and publishing again uses them.

The signed sizes are limited to 10 MiB for the package archive, [like on crates.io](https://doc.rust-lang.org/cargo/reference/publishing.html), and to 100 MiB for all files of a release. The operator can change both.

### Download

`GET /v1/blobs/{digest}` sends the file, or redirects to a public URL of the storage if the operator configures one. Clients verify size and digest in both cases, so the storage does not have to be trusted.

### Storage

The server uses the [`object_store`](https://docs.rs/object_store/latest/object_store/) crate, which has one interface for S3-compatible services, local directories, and memory. A local directory is the default, so a small registry and the tests need no further service. MinIO is no longer necessary for development.

## Alternatives

- **Upload the files first, then publish the release**, as [OCI registries](https://github.com/opencontainers/distribution-spec/blob/main/spec.md) do: allows resuming and skipping files that exist. But at that time nothing connects a file with an owner, so the registry needs accounts or tokens against misuse, and has to delete files that no release uses.
- **Pre-signed URLs for S3**, as in the earlier draft of the specification: the files do not pass through the server, which saves traffic. But every registry needs S3, and the server has to check the files after the upload.
- **Files in PostgreSQL:** one transaction covers everything, but the database and its backups become large.

One request is also how [Cargo publishes](https://doc.rust-lang.org/cargo/reference/registry-web-api.html).

## Consequences

- A failed upload has to be repeated completely. If large assets become common, an upload in parts can be added for files that a signed release names.
- All uploads, and without a public URL also all downloads, pass through the server.
- A local directory needs its own backup, together with the database.
