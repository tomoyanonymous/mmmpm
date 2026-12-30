//! Confirmed keys, and the pause of the registry

use sea_orm_migration::{prelude::*, schema::*};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(ConfirmedKeys::Table)
                    .col(text(ConfirmedKeys::Key).primary_key())
                    .col(timestamp_with_time_zone(ConfirmedKeys::CreatedAt))
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table(Pauses::Table)
                    .col(integer(Pauses::Id).primary_key())
                    .col(text(Pauses::Reason))
                    .col(timestamp_with_time_zone(Pauses::CreatedAt))
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(Pauses::Table).to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table(ConfirmedKeys::Table).to_owned())
            .await
    }
}

/// Keys that can register names
#[derive(DeriveIden)]
enum ConfirmedKeys {
    Table,
    Key,
    CreatedAt,
}

/// Reason why nothing new is accepted, in at most one row
#[derive(DeriveIden)]
enum Pauses {
    Table,
    Id,
    Reason,
    CreatedAt,
}
