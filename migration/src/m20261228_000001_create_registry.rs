//! Tables for package names, their owners, and releases

use sea_orm_migration::{prelude::*, schema::*};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(Works::Table)
                    .col(big_integer(Works::Id).auto_increment().primary_key())
                    .col(text_uniq(Works::Name))
                    .col(text_uniq(Works::ModuleName))
                    .col(timestamp_with_time_zone(Works::CreatedAt))
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table(NameRecords::Table)
                    .col(text(NameRecords::Digest).primary_key())
                    .col(big_integer(NameRecords::WorkId))
                    .col(integer(NameRecords::Position))
                    .col(blob(NameRecords::Payload))
                    .col(json_binary(NameRecords::Signatures))
                    .col(timestamp_with_time_zone(NameRecords::CreatedAt))
                    .foreign_key(
                        ForeignKey::create()
                            .from(NameRecords::Table, NameRecords::WorkId)
                            .to(Works::Table, Works::Id),
                    )
                    // A chain cannot fork: only one record follows another.
                    .index(
                        Index::create()
                            .name("name_records_work_id_position_key")
                            .unique()
                            .col(NameRecords::WorkId)
                            .col(NameRecords::Position),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table(Releases::Table)
                    .col(text(Releases::Digest).primary_key())
                    .col(big_integer(Releases::WorkId))
                    .col(text(Releases::Version))
                    .col(text(Releases::VersionKey))
                    .col(blob(Releases::Payload))
                    .col(json_binary(Releases::Signatures))
                    .col(boolean(Releases::Yanked).default(false))
                    .col(timestamp_with_time_zone(Releases::CreatedAt))
                    .foreign_key(
                        ForeignKey::create()
                            .from(Releases::Table, Releases::WorkId)
                            .to(Works::Table, Works::Id),
                    )
                    .index(
                        Index::create()
                            .name("releases_work_id_version_key_key")
                            .unique()
                            .col(Releases::WorkId)
                            .col(Releases::VersionKey),
                    )
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(Releases::Table).to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table(NameRecords::Table).to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table(Works::Table).to_owned())
            .await
    }
}

/// Registered package names
#[derive(DeriveIden)]
enum Works {
    Table,
    Id,
    Name,
    /// mimium module of the package. Names with the same module count as one name.
    ModuleName,
    CreatedAt,
}

/// Signed records of the owners of a name
#[derive(DeriveIden)]
enum NameRecords {
    Table,
    Digest,
    WorkId,
    /// Place in the chain, starting with 0
    Position,
    /// Exact bytes that were signed
    Payload,
    Signatures,
    CreatedAt,
}

/// Signed releases
#[derive(DeriveIden)]
enum Releases {
    Table,
    Digest,
    WorkId,
    Version,
    /// Version without build metadata, which does not distinguish releases
    VersionKey,
    /// Exact bytes that were signed
    Payload,
    Signatures,
    Yanked,
    CreatedAt,
}
