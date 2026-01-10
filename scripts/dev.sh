#!/usr/bin/env bash
set -e

# Start development services
echo "Starting development services..."
cd "$(dirname "$0")/.."

# Start docker services
docker compose -f docker/compose.yml up -d

# Wait for services to be healthy
echo "Waiting for services to be ready..."
sleep 5

# Run migrations if needed
if command -v sea-orm-cli &> /dev/null; then
    echo "Running database migrations..."
    DATABASE_URL="postgres://mmmpm:mmmpm_dev_password@localhost:5432/mmmpm_registry" sea-orm-cli migrate up
fi

echo "Development services are ready!"
echo "PostgreSQL: postgres://mmmpm:mmmpm_dev_password@localhost:5432/mmmpm_registry"
echo "MinIO Console: http://localhost:9001 (mmmpm / mmmpm_dev_password)"
echo "MinIO API: http://localhost:9000"
echo ""
echo "To run the server: cargo run -p mmmpm-server"
echo "To run the client: cargo run -p mmmpm-client -- <args>"
