# mmmpm: mimium package manager / play music

## Overview

mmmpm is an OSS-friendly package registry and client for the music programming language mimium (https://mimium.org). Packages (works/releases) are authored and signed by creators. Labels are **signed curations**, and the system supports multiple registries so clients can verify signatures across mirrors.

## Links
- Development setup: [Development Guide](./Development.md)
- Protocol & API specification: [docs/spec/README.md](docs/spec/README.md)
- Architecture decisions: [docs/adr](docs/adr)
- Operations notes: [docs/ops](docs/ops)

## Getting Started (users)

### Install the CLI
```bash
cargo install --path ./crates/client
```

### Configure a registry
```bash
mmmpm config set registry https://registry.mimium.org
```

### Initialize a package
Create a new mmmpm package in the current directory:

```bash
mmmpm init <package-name>
```

This generates a `mmmpm.toml` manifest file with:
- **name**: Package identifier (lowercase letters, numbers, hyphens, underscores only)
- **version**: Semantic version (defaults to 0.1.0)
- **author**: Your name (auto-detected from git config or saved config)
- **author_email**: Your email (optional)
- **license**: License identifier (defaults to MIT)
- **type**: Package type - `library` (reusable) or `work` (standalone composition)
- **dependencies**: Package dependencies with semantic version constraints

Example generated `mmmpm.toml`:
```toml
name = "my-synth"
version = "0.1.0"
author = "Your Name"
author_email = "you@example.com"
license = "MIT"
type = "library"

[dependencies]
# Add dependencies here: package-name = "^1.0"
```

**Author resolution** (in order):
1. Saved config in `~/.mmmpm/config`
2. Git config (`user.name` and `user.email`)
3. Interactive prompt (saved to config for future use)

### Add a dependency
Add a package from the registry to your project dependencies:

```bash
mmmpm add <package-name>
mmmpm add <package-name> "^1.0.0"  # with specific version requirement
```

This command:
1. Fetches available versions from the registry (`/packages/<name>/versions`)
2. Resolves the best matching version (latest by default, or matching the requirement)
3. Downloads the package to `~/.mmmpm/caches/`
4. Updates `mmmpm.toml` with the new dependency and version requirement
5. Updates `mmmpm.lock` with the resolved version and checksum
6. Creates a symlink in `mmmpm_packages/` pointing to the cached package

Version requirements follow common semver patterns:
- `^1.2.3` - Caret: compatible with version (≥1.2.3, <2.0.0)
- `>=2.0.0` - Greater than or equal
- `~1.2.3` - Tilde: compatible with minor version (≥1.2.3, <1.3.0)
- `1.2.3` - Default to caret (^1.2.3)

### Install a package
```bash
mmmpm install <work-name>
```

## Contributing

We welcome contributions! See [Development Guide](./Development.md) for environment setup, building from source, running tests, and code style.

## Roadmap

- M0 (scaffolding): workspace compiles; docker-compose for postgres + minio; basic server health endpoint
- M1 (read-only registry): read endpoints for works/releases/labels/label-states/label-releases; store & query in postgres
- M2 (publish with signature verification): POST publish endpoints; signature verification in `crates/common`; label state policy (threshold=1)
- M3 (client install & verify): client fetch/verify/download/sha verify; local cache
- M4 (label UX): trust store for label pubkeys; `label install --latest`
- M5 (hardening): caching headers (ETag); basic rate limiting; audit logs of publish events

## ADRs to write (docs/adr)
- ADR-0001: Canonical serialization strategy (JSON vs CBOR)
- ADR-0002: Label state chain model and verification strictness
- ADR-0003: Blob storage addressing and upload strategy
- ADR-0004: Multi-registry resolution policy in client

## Open Questions
- Multi-sig threshold support (2-of-3) and key rotation UX
- User accounts and web UI
- Payment service integration and license certificates
- OCI adoption as transport layer


