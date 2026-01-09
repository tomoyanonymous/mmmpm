# Database Migrations

SQLx migrations will be stored in this directory.

To create a new migration:
```bash
sqlx migrate add <migration_name>
```

To run migrations:
```bash
DATABASE_URL="postgres://mmmpm:mmmpm_dev_password@localhost:5432/mmmpm_registry" sqlx migrate run
```
