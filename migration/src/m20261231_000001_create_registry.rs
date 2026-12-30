//! All tables of the registry
//!
//! After the first deployment, do not change this file. Add a new migration instead.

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
                    .col(text_null(Works::BlockedReason))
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
                    .col(text_null(Releases::LastYank))
                    .col(timestamp_with_time_zone_null(Releases::RemovedAt))
                    .col(text_null(Releases::RemovedReason))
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
            .await?;
        manager
            .create_table(
                Table::create()
                    .table(Yanks::Table)
                    .col(text(Yanks::Digest).primary_key())
                    .col(text(Yanks::Release))
                    .col(blob(Yanks::Payload))
                    .col(json_binary(Yanks::Signatures))
                    .col(timestamp_with_time_zone(Yanks::CreatedAt))
                    .foreign_key(
                        ForeignKey::create()
                            .from(Yanks::Table, Yanks::Release)
                            .to(Releases::Table, Releases::Digest),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table(ReleaseFiles::Table)
                    .col(text(ReleaseFiles::Release))
                    .col(text(ReleaseFiles::File))
                    .col(big_integer(ReleaseFiles::Size))
                    .primary_key(
                        Index::create()
                            .col(ReleaseFiles::Release)
                            .col(ReleaseFiles::File),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .from(ReleaseFiles::Table, ReleaseFiles::Release)
                            .to(Releases::Table, Releases::Digest),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("release_files_file_idx")
                    .table(ReleaseFiles::Table)
                    .col(ReleaseFiles::File)
                    .to_owned(),
            )
            .await?;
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
            .await?;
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
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(Agreements::Table).to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table(Policies::Table).to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table(Pauses::Table).to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table(ConfirmedKeys::Table).to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table(ReleaseFiles::Table).to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table(Yanks::Table).to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table(Releases::Table).to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table(NameRecords::Table).to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table(Works::Table).to_owned())
            .await?;
        Ok(())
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
    /// Why the operator accepts nothing new for the name
    BlockedReason,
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
    /// Digest of the latest yank statement
    LastYank,
    /// When the operator removed the release
    RemovedAt,
    RemovedReason,
    CreatedAt,
}

/// Signed statements that withdraw a release or allow it again
#[derive(DeriveIden)]
enum Yanks {
    Table,
    Digest,
    Release,
    /// Exact bytes that were signed
    Payload,
    Signatures,
    CreatedAt,
}

/// Files of the releases. Rows of removed releases stay until the file is deleted.
#[derive(DeriveIden)]
enum ReleaseFiles {
    Table,
    Release,
    File,
    Size,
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
