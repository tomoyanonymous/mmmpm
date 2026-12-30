# ADR-0003: Storage and upload of artifacts

- Status: Accepted
- Date: 2026-12-28

## Context

A release names its files, such as the package archive, by their SHA-256 digest and size. The registry has to receive these files, keep them, and hand them out. Because a version can be published only once, a release without its files would be broken forever.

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

The signed sizes are limited to 10 MiB for the package archive, [like on crates.io](https://doc.rust-lang.org/cargo/reference/publishing.html), and to 1 GiB for all files of a release. Recordings are assets, so only the second limit applies to them. 1 GiB is about one hour of stereo sound in 24 bit and 48 kHz without compression. The operator can change both limits.

### Download

`GET /v1/blobs/{digest}` sends the file, or redirects to a public URL of the storage if the operator configures one. Clients verify size and digest in both cases, so the storage does not have to be trusted.

### Storage

The server uses the [`object_store`](https://docs.rs/object_store/latest/object_store/) crate, which has one interface for S3-compatible services, local directories, and memory. A local directory is the default, so a small registry and the tests need no further service. An S3-compatible service is only necessary to try the S3 interface.

## Alternatives

- **Upload the files first, then publish the release**, as [OCI registries](https://github.com/opencontainers/distribution-spec/blob/main/spec.md) do: allows resuming and skipping files that exist. But at that time nothing connects a file with an owner, so the registry needs accounts or tokens against misuse, and has to delete files that no release uses.
- **Pre-signed URLs for S3**, as in the earlier draft of the specification: the files do not pass through the server, which saves traffic. But every registry needs S3, and the server has to check the files after the upload.
- **Files in PostgreSQL:** one transaction covers everything, but the database and its backups become large.

One request is also how [Cargo publishes](https://doc.rust-lang.org/cargo/reference/registry-web-api.html).

## Consequences

- A failed upload has to be repeated completely, which takes several minutes for a release near the limit. An upload in parts can be added later for files that a signed release names, without a change of the release format.
- A proxy in front of the server can have a lower limit. [Cloudflare allows 100 MB per request](https://developers.cloudflare.com/support/troubleshooting/http-status-codes/4xx-client-error/error-413/) on its free plan, for example.
- All uploads, and without a public URL also all downloads, pass through the server.
- A local directory needs its own backup, together with the database.
