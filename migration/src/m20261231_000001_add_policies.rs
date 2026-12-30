//! Policies of the registry, and the authors who agreed to them

use sea_orm_migration::{prelude::*, schema::*};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(Policies::Table)
                    .col(text(Policies::Digest).primary_key())
                    .col(text(Policies::Text))
                    .col(timestamp_with_time_zone(Policies::CreatedAt))
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table(Agreements::Table)
                    .col(text(Agreements::Key))
                    .col(text(Agreements::Version))
                    .col(text(Agreements::Policy))
                    .col(text(Agreements::Signature))
                    .col(timestamp_with_time_zone(Agreements::CreatedAt))
                    .primary_key(
                        Index::create()
                            .col(Agreements::Key)
                            .col(Agreements::Version),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .from(Agreements::Table, Agreements::Policy)
                            .to(Policies::Table, Policies::Digest),
                    )
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(Agreements::Table).to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table(Policies::Table).to_owned())
            .await
    }
}

/// Every text to which someone agreed
#[derive(DeriveIden)]
enum Policies {
    Table,
    Digest,
    Text,
    CreatedAt,
}

/// Agreements of authors, one for each key and version
#[derive(DeriveIden)]
enum Agreements {
    Table,
    Key,
    Version,
    Policy,
    Signature,
    CreatedAt,
}
