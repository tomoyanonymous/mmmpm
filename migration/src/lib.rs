//! Database migrations of the mmmpm registry server

pub use sea_orm_migration::prelude::*;

mod m20261228_000001_create_registry;
mod m20261230_000002_withdraw_releases;
mod m20261230_000003_protect_registry;
mod m20261231_000001_add_policies;

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20261228_000001_create_registry::Migration),
            Box::new(m20261230_000002_withdraw_releases::Migration),
            Box::new(m20261230_000003_protect_registry::Migration),
            Box::new(m20261231_000001_add_policies::Migration),
        ]
    }
}
