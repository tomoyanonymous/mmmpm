# ADR-0008: Yanking and removal of releases

- Status: Proposed
- Date: 2026-12-30

## Context

Published versions are permanent, so that projects keep working. Still, authors publish versions with serious bugs, and a public registry receives malware, spam, and content that infringes the rights of others. Owners also lose their keys.

## Decision

### Yanking by the owner

The owner can withdraw a version. As [in Cargo](https://doc.rust-lang.org/cargo/commands/cargo-yank.html), nothing is deleted: projects that have the version in `mmmpm.lock` can still install it, but it is not selected newly. The owner can undo this.

A yank is a signed statement (`application/vnd.mmmpm.yank.v1+json`) with the release, the latest name record of the package, and the previous statement about the same release. Because of the last one, nobody can send an old statement again. The registry stores the statements.

Clients only see the flag `yanked`. They do not verify the statement, because a registry that wants to hide a version can also leave it out.

### Removal by the operator

The operator can remove a version, or all versions of a name, with a reason that is public.

- The registry deletes the files that no other release uses.
- The release is not listed, and requests for it are answered with the reason (status 410). This also stops projects that have it in their lock file, unless it is in the cache of the user.
- The version number stays used, and the same release cannot be published again.
- The registry keeps the signed release in its database, as evidence of who published it.

The operator can also block a name, so that its owner cannot publish releases, change keys, or yank. This happens automatically if all versions are removed. The name is not given to someone else by this.

### New owner for a name

If all keys of a name are lost, the new owner signs a name record with `reset` ([ADR-0005](0005-package-name-ownership.md)) and sends it to the operator, who adds it. The signature shows that the new owner has the key. It cannot be used after the name records change. The operator has to find out by other means whether the request is justified.

### Access

There are no endpoints for the operator. The commands of `mmmpm-server` use the database and the storage directly, so there is no password or token that could leak.

## Alternatives

- **Deletion by the owner**, as [npm allows within 72 hours](https://docs.npmjs.com/policies/unpublish/): breaks projects that depend on the version. The owner can ask the operator instead.
- **An operator key for signed requests:** allows administration from another computer, but one more key has to be protected.

## Consequences

- Copies in caches of users, and of a content delivery network in front of the storage, remain after a removal. The operator has to clear the latter.
- Packages that depend on a removed package cannot be installed, unless another version fits.
