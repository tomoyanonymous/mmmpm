#!/usr/bin/env bash
set -e

echo "Running cargo clippy..."
cd "$(dirname "$0")/.."

cargo clippy --workspace --all-targets -- -D warnings

echo "Linting complete!"
