# Development Guide

## Tech Stack (MVP)

### Server
- Rust stable
- Actix-web
- SQLx + PostgreSQL
- Object storage: S3-compatible (SeaweedFS in dev)
- Auth: Session for UI later; for MVP, API uses signed payloads + optional bearer token for write ops.

### Client
- Rust CLI (clap)
- Fetch metadata via HTTP
- Verify signatures offline
- Download blobs and verify digests

### Crypto / Encoding
- Signatures: Ed25519
- Digests: SHA-256
- Payload encoding: JSON
- Signing: DSSE envelopes that carry the signed bytes, so no canonical form is needed ([ADR-0001](docs/adr/0001-signed-payloads.md))


## Prerequisites

### Required
- **Rust**: 1.70 or later
  - Install via [rustup](https://rustup.rs/)
  - `rustup update` to keep up-to-date

- **Docker & Docker Compose**: For running PostgreSQL and an S3-compatible service locally
  - Docker Desktop or Docker Engine v20.10+
  - Docker Compose v1.29.0+ (includes `--wait` flag support)

- **PostgreSQL CLI tools** (optional, for manual DB queries)
  - macOS: `brew install postgresql`
  - Ubuntu/Debian: `apt install postgresql-client`

## Project Structure

```
crates/
├── common/          # Shared types, crypto utilities, serialization
├── server/          # Actix-web registry server
├── client/          # CLI client for package management
└── signer/          # Local signing helper (device keys, keychain)

docs/
├── spec/            # Protocol and data format specifications
├── adr/             # Architecture Decision Records
└── ops/             # Deployment and operations documentation

migration/           # SeaORM database migrations
scripts/
├── dev.sh           # Setup development environment
├── fmt.sh           # Format code
├── lint.sh          # Lint code
└── seed_dev_data.sh # Populate development data
```

## Quick Start

### 1. Initialize Development Environment

```bash
# Clone the repository
git clone https://github.com/tomoyanonymous/mmmpm.git
cd mmmpm

# Run setup script to start services
./scripts/dev.sh
```

This script:
- Starts containers with PostgreSQL and an S3-compatible service ([SeaweedFS](https://github.com/seaweedfs/seaweedfs))
- Waits for services to be healthy
- Displays connection information

**Services started:**
- **PostgreSQL**: `postgres://mmmpm:mmmpm_dev_password@localhost:5432/mmmpm_registry`
- **S3**: http://localhost:9000, with the bucket `files` (credentials: `mmmpm` / `mmmpm_dev_password`)

### 2. Running the Server

```bash
# Build and run the server
cargo run -p mmmpm-server

# Or with release optimizations
cargo run --release -p mmmpm-server
```

The server reads these environment variables:

| Variable | Default | Meaning |
|---|---|---|
| `MMMPM_REGISTRY_URL` | `http://127.0.0.1:8080` | Identity of the registry. Every name record contains it, so it cannot change after the first name is registered |
| `MMMPM_LISTEN` | `127.0.0.1:8080` | Address on which the server listens |
| `DATABASE_URL` | database of `docker/compose.yml` | PostgreSQL database |
| `MMMPM_STORAGE` | `mmmpm-files` | Directory for the files of releases, or a URL such as `s3://bucket/path`. An S3-compatible service is configured with variables such as `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_REGION` and `AWS_ENDPOINT` |
| `MMMPM_DOWNLOAD_URL` | none | Public address of the storage, to which downloads are redirected |
| `MMMPM_MAX_PACKAGE_SIZE` | 10 MiB | Limit of a package archive in bytes |
| `MMMPM_MAX_RELEASE_SIZE` | 1 GiB | Limit of all files of a release in bytes |

### 3. Running the Client

```bash
# Show help
cargo run -p mmmpm -- --help

# Example: install a package
cargo run -p mmmpm -- install <package-name>
```

## Development Workflow

### Code Quality

**Format code** (required before commit):
```bash
./scripts/fmt.sh
# or manually
cargo fmt --all
```

**Check for warnings**:
```bash
./scripts/lint.sh
# or manually
cargo clippy --all-targets --all-features
```

### Building

```bash
# Build all crates
cargo build

# Build specific crate
cargo build -p mmmpm-server
cargo build -p mmmpm

# Build with optimizations
cargo build --release
```

### Testing

```bash
# Run all tests
cargo test

# Run tests for specific crate
cargo test -p mmmpm-common

# Run with output
cargo test -- --nocapture

# Run the server tests, which need the services of docker/compose.yml. MMMPM_TEST_DATABASE_URL
# selects another database, and MMMPM_TEST_STORAGE another bucket, such as s3://my-bucket together
# with AWS_ENDPOINT, AWS_REGION, AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY
cargo test -p mmmpm-server -- --ignored

# Run the client tests that need PostgreSQL, or mimium-cli (set MMMPM_MIMIUM_CLI if it is not in PATH)
cargo test -p mmmpm -- --ignored
```

[Release of the mmmpm command](docs/ops/release.md) describes how releases are built.

GitHub Actions runs the checks in [.github/workflows/ci.yml](.github/workflows/ci.yml) on every push: formatting, clippy, all tests, and the tests that need PostgreSQL or mimium on Linux, and the client tests on Windows. The client tests run on macOS only for `main`.

### Database Migrations

The migrations are in `migration/`. The server applies all pending migrations when it starts, so you only need the commands below to inspect or revert them. They use `DATABASE_URL`:

```bash
export DATABASE_URL="postgres://mmmpm:mmmpm_dev_password@localhost:5432/mmmpm_registry"
cargo run -p migration -- status
cargo run -p migration -- down
```

#### Creating a new migration

```bash
cd migration && cargo run -- generate <migration_name>
```

This creates a file in `migration/src/` with a timestamp prefix.

Do not change, rename or delete a migration after the first deployment of a registry, because its database records which ones were applied. Add a new one instead.

Before that, all migrations were combined into one. If the server reports that a migration file is missing, your local database is from before this. Create its tables again, which deletes all data in it:

```bash
cargo run -p migration -- fresh
```

## Development Utilities

### Seeding Development Data

```bash
./scripts/seed_dev_data.sh
```

Populates the database with sample packages and labels for testing.

### Managing Docker Services

```bash
# View running containers
docker compose -f docker/compose.yml ps

# View logs
docker compose -f docker/compose.yml logs postgres
docker compose -f docker/compose.yml logs s3

# Stop all services
docker compose -f docker/compose.yml down

# Stop and remove volumes (careful!)
docker compose -f docker/compose.yml down -v

# Restart services
docker compose -f docker/compose.yml restart
```

### Accessing PostgreSQL

```bash
# Connect with psql
psql -h localhost -U mmmpm -d mmmpm_registry
# Password: mmmpm_dev_password

# Query examples
SELECT * FROM works;
SELECT digest, version, yanked FROM releases;
```

### Using the S3 service

The server uses the bucket `files` with these settings:

```bash
export AWS_ENDPOINT=http://localhost:9000 AWS_ALLOW_HTTP=true AWS_REGION=us-east-1
export AWS_ACCESS_KEY_ID=mmmpm AWS_SECRET_ACCESS_KEY=mmmpm_dev_password
MMMPM_STORAGE=s3://files cargo run -p mmmpm-server
```

### Testing the deployment

[deploy/test/run.sh](deploy/test/run.sh) starts the [production setup](docs/ops/deployment.md) with HTTPS on `localhost`, publishes a package, deletes everything except the backup, and restores it. It needs the ports 80 and 443:

```bash
cargo build -p mmmpm
deploy/test/run.sh local target/debug/mmmpm    # files in a volume
deploy/test/run.sh s3 target/debug/mmmpm       # files in an S3-compatible service
```

## Troubleshooting

### Services won't start
```bash
# Check Docker is running
docker ps

# Check for port conflicts
lsof -i :5432  # PostgreSQL
lsof -i :9000  # S3

# Clean up and restart
docker compose -f docker/compose.yml down -v
./scripts/dev.sh
```

### Database connection issues
```bash
# Verify PostgreSQL is running
docker compose -f docker/compose.yml ps postgres

# Check logs
docker compose -f docker/compose.yml logs postgres

# Manual connection test
psql -h localhost -U mmmpm -d mmmpm_registry
```

### Migration failures
```bash
# View migration status (needs DATABASE_URL)
cargo run -p migration -- status

# Check database structure
psql -h localhost -U mmmpm -d mmmpm_registry -c "\dt"
```

### Cargo build issues
```bash
# Clean build artifacts
cargo clean

# Update dependencies
cargo update

# Check for incompatibilities
cargo check
```

## Crate Overview

### `common` (mmmpm-common)
Shared utilities used by server, client, and signer:
- **crypto**: Ed25519 signing/verification, SHA2 hashing
- **types**: Core domain types (Package, Release, Label, etc.)
- **serialization**: Serde configurations for consistent JSON encoding

### `server` (mmmpm-server)
Registry server providing HTTP API for package management:
- Built with Actix-web
- PostgreSQL backend with SQLx
- S3-compatible object storage (such as Cloudflare R2 or AWS S3)
- API endpoints for package operations, releases, and label management

### `client` (mmmpm)
CLI tool for interacting with the registry:
- Install packages from registry
- Verify package signatures
- Manage local package cache
- Upload and publish packages (with signing)

### `signer` (mmmpm-signer)
Optional module for local key management:
- Device key generation and storage
- Signature operations
- Keychain integration (platform-specific)

## Code Style and Best Practices

Follow the guidelines in [AGENTS.md](../AGENTS.md):

- **Use iterators**: Prefer `.map()`, `.filter()` over loops
- **Avoid mutations**: Minimize mutable variables
- **Code formatting**: Run `cargo fmt` before commits
- **Warnings**: Fix with `cargo clippy`
- **Documentation**: Write `///` comments for public APIs, `//!` at file tops
- **Comments**: Use English; keep brief when code is self-explanatory
- **Assertions**: Use `debug_assert!` for debugging, `assert!` for invariants

## IDE Setup

### VS Code
Recommended extensions:
- [Rust Analyzer](https://marketplace.visualstudio.com/items?itemName=rust-lang.rust-analyzer)
- [Even Better TOML](https://marketplace.visualstudio.com/items?itemName=tamasfe.even-better-toml)
- [CodeLLDB](https://marketplace.visualstudio.com/items?itemName=vadimcn.vscode-lldb) (debugging)

## Useful Commands Reference

```bash
# Development setup
./scripts/dev.sh              # Start services and run migrations

# Building and testing
cargo build                   # Debug build
cargo build --release        # Release build
cargo test                   # Run all tests
cargo check                  # Quick syntax check

# Code quality
cargo fmt --all              # Format code
cargo clippy --all          # Lint checks
./scripts/lint.sh            # Run linter

# Running
cargo run -p mmmpm-server   # Start server
cargo run -p mmmpm -- --help  # Client help

# Database
cargo run -p migration -- status  # Show migrations

# Docker
docker compose -f docker/compose.yml up -d --wait
docker compose -f docker/compose.yml down
docker compose -f docker/compose.yml logs -f
```

## Additional Resources

- [Architecture Decisions](../docs/adr/) - Design decisions and rationale
- [Protocol Specification](../docs/spec/) - Data formats and API contracts
- [Operations Guide](../docs/ops/) - Deployment and production setup
- [Rust Book](https://doc.rust-lang.org/book/) - Rust language fundamentals
- [Actix-web Docs](https://actix.rs/) - Web framework documentation
- [SeaORM Docs](https://www.sea-ql.org/SeaORM/) - ORM documentation
