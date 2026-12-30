//! Database migrations of the mmmpm registry server

pub use sea_orm_migration::prelude::*;

mod m20261231_000001_create_registry;

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![Box::new(m20261231_000001_create_registry::Migration)]
    }
}
