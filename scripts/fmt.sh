#!/usr/bin/env bash
set -e

echo "Running cargo fmt..."
cd "$(dirname "$0")/.."

cargo fmt --all

echo "Formatting complete!"
