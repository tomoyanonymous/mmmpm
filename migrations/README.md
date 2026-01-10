# Database Migrations

SeaORM migrations will be stored in this directory.

To create a new migration:
```bash
sea-orm-cli migrate generate <migration_name>
```

To run migrations:
```bash
DATABASE_URL="postgres://mmmpm:mmmpm_dev_password@localhost:5432/mmmpm_registry" sea-orm-cli migrate up
```
