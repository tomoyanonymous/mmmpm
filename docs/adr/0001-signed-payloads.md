# ADR-0001: Signed payloads

- Status: Proposed
- Date: 2026-12-27

## Context

Authors, name owners and labels sign their data. A verifier has to check a signature against exactly the bytes that were signed. The earlier draft signed canonical JSON or CBOR, for which every implementation has to serialize equal data into equal bytes.

## Decision

Use [DSSE v1](https://github.com/secure-systems-lab/dsse/blob/master/protocol.md) with Ed25519.

- The payload is JSON, transmitted as the exact bytes that were signed (`payload` in the DSSE JSON envelope). Nobody serializes it again, so no canonical form is needed.
- `payloadType` separates the kinds of payload: `application/vnd.mmmpm.release.v1+json`, `application/vnd.mmmpm.name.v1+json`, and likewise for label states and label releases. A signature for one kind is not valid for another.
- The digest of a signed object is the SHA-256 of its payload bytes. It does not change when a signature is added.
- `keyid` is only a hint. DSSE does not authenticate it.
- A verifier parses the same bytes that it verified, and rejects payload types that it does not know.

## Alternatives

- **Canonical JSON ([RFC 8785](https://www.rfc-editor.org/rfc/rfc8785)):** the signed data stays readable, but the author's client, the server and every verifier need the same canonicalization.
- **Canonical CBOR:** has the same requirement, and is harder to inspect.

## Consequences

- The payload is base64 in the envelope, so it is larger and has to be decoded to read it.
- PostgreSQL has to store the payload bytes. A `jsonb` column can only be an index, because it does not keep the original bytes.
