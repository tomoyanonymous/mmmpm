//! Yank statements, removed releases, blocked names, and the files of each release

use sea_orm_migration::{prelude::*, schema::*};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table(Works::Table)
                    .add_column(text_null(Works::BlockedReason))
                    .to_owned(),
            )
            .await?;
        manager
            .alter_table(
                Table::alter()
                    .table(Releases::Table)
                    .add_column(text_null(Releases::LastYank))
                    .add_column(timestamp_with_time_zone_null(Releases::RemovedAt))
                    .add_column(text_null(Releases::RemovedReason))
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
        // Releases that were published before this migration
        manager
            .get_connection()
            .execute_unprepared(
                "INSERT INTO release_files (release, file, size)
                 SELECT DISTINCT releases.digest, artifact->>'digest', (artifact->>'size')::bigint
                 FROM releases, jsonb_array_elements(
                     convert_from(releases.payload, 'UTF8')::jsonb->'artifacts') AS artifact",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(ReleaseFiles::Table).to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table(Yanks::Table).to_owned())
            .await?;
        manager
            .alter_table(
                Table::alter()
                    .table(Releases::Table)
                    .drop_column(Releases::LastYank)
                    .drop_column(Releases::RemovedAt)
                    .drop_column(Releases::RemovedReason)
                    .to_owned(),
            )
            .await?;
        manager
            .alter_table(
                Table::alter()
                    .table(Works::Table)
                    .drop_column(Works::BlockedReason)
                    .to_owned(),
            )
            .await
    }
}

#[derive(DeriveIden)]
enum Works {
    Table,
    /// Why the operator accepts nothing new for the name
    BlockedReason,
}

#[derive(DeriveIden)]
enum Releases {
    Table,
    Digest,
    /// Digest of the latest yank statement
    LastYank,
    /// When the operator removed the release
    RemovedAt,
    RemovedReason,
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

/// Files of the releases that are not removed
#[derive(DeriveIden)]
enum ReleaseFiles {
    Table,
    Release,
    File,
    Size,
}
