//! Operations that only the operator of the registry can do
//!
//! There are no endpoints for them. They need access to the database, see ADR-0008.

use crate::entity::{release, release_file, work};
use crate::error::RegistryError;
use crate::registry::{
    add_name_record, check_time, find_work, latest_record, lock_work, trusted_history, version_key,
    Registry,
};
use chrono::Utc;
use futures_util::{stream, TryStreamExt};
use mmmpm_common::crypto::{Digest, PublicKey};
use mmmpm_common::dsse::Envelope;
use mmmpm_common::name_record::NameRecord;
use sea_orm::sea_query::Expr;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DbBackend, EntityTrait, QueryFilter, Statement, TransactionTrait,
};
use semver::Version;

/// Result of removing releases
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removal {
    /// Releases that were not removed before
    pub releases: u64,
    /// Number of files that were deleted
    pub deleted: usize,
    /// Number of files that are not in the storage
    pub missing: usize,
    /// Releases that keep files of the removed ones available, as name and version
    pub sharing: Vec<String>,
}

/// Change of the owner of a name
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerReset {
    pub name: String,
    pub old_keys: Vec<PublicKey>,
    pub new_keys: Vec<PublicKey>,
    /// Why the new owner cannot publish, if the name is blocked
    pub blocked: Option<String>,
}

/// Files that no visible release uses any more
const UNUSED_FILES: &str = "SELECT DISTINCT file FROM release_files \
    JOIN releases ON releases.digest = release_files.release \
    WHERE releases.removed_at IS NOT NULL AND NOT EXISTS (\
        SELECT 1 FROM release_files AS other \
        JOIN releases AS visible ON visible.digest = other.release \
        WHERE other.file = release_files.file AND visible.removed_at IS NULL)";

/// Visible releases that have a file of a removed release of the name `$1`
const SHARING_RELEASES: &str = "SELECT DISTINCT works.name || ' ' || visible.version AS release \
    FROM releases \
    JOIN release_files ON release_files.release = releases.digest \
    JOIN release_files AS other ON other.file = release_files.file \
    JOIN releases AS visible ON visible.digest = other.release \
    JOIN works ON works.id = visible.work_id \
    WHERE releases.work_id = $1 AND releases.removed_at IS NOT NULL \
        AND visible.removed_at IS NULL \
    ORDER BY release";

impl Registry {
    /// Remove a version, or all versions of a name, with the files that nothing else uses.
    ///
    /// A removed version cannot be published again. If all versions are removed, the name is also
    /// blocked. If deleting the files fails, the releases are removed nevertheless, and another
    /// call deletes the remaining files.
    pub async fn remove(
        &self,
        name: &str,
        version: Option<&Version>,
        reason: &str,
    ) -> Result<Removal, RegistryError> {
        let transaction = self.db.begin().await?;
        let work = lock_work(&transaction, name).await?;
        let with_version = |version: &Version| {
            release::Column::WorkId
                .eq(work.id)
                .and(release::Column::VersionKey.eq(version_key(version)))
        };
        if let Some(version) = version {
            release::Entity::find()
                .filter(with_version(version))
                .one(&transaction)
                .await?
                .ok_or_else(|| RegistryError::UnknownVersion {
                    name: work.name.clone(),
                    version: version.clone(),
                })?;
        } else {
            set_block(&transaction, &work, Some(reason)).await?;
        }
        let releases = release::Entity::update_many()
            .col_expr(release::Column::RemovedAt, Expr::value(Utc::now()))
            .col_expr(release::Column::RemovedReason, Expr::value(reason))
            .filter(version.map_or_else(|| release::Column::WorkId.eq(work.id), with_version))
            .filter(release::Column::RemovedAt.is_null())
            .exec(&transaction)
            .await?
            .rows_affected;
        transaction.commit().await?;

        let (deleted, missing) = self.delete_unused_files().await?;
        let sharing = self
            .db
            .query_all(Statement::from_sql_and_values(
                DbBackend::Postgres,
                SHARING_RELEASES,
                [work.id.into()],
            ))
            .await?
            .into_iter()
            .map(|row| row.try_get("", "release"))
            .collect::<Result<_, _>>()?;
        Ok(Removal {
            releases,
            deleted,
            missing,
            sharing,
        })
    }

    /// Delete the files that only removed releases have. Returns the numbers of files that were
    /// deleted, and that are not in the storage.
    ///
    /// The database remembers the missing files, because they may be in the storage of the server
    /// if the operator selected another one by mistake.
    async fn delete_unused_files(&self) -> Result<(usize, usize), RegistryError> {
        let transaction = self.db.begin().await?;
        // No release can start to use one of the files until the end of the transaction.
        transaction
            .execute_unprepared(&format!(
                "SELECT pg_advisory_xact_lock({})",
                Self::FILE_LOCK
            ))
            .await?;
        let unused = transaction
            .query_all(Statement::from_string(DbBackend::Postgres, UNUSED_FILES))
            .await?
            .into_iter()
            .map(|row| {
                row.try_get::<String>("", "file")?
                    .parse()
                    .map_err(RegistryError::StoredDigest)
            })
            .collect::<Result<Vec<Digest>, RegistryError>>()?;
        let total = unused.len();
        let deleted: Vec<Digest> = stream::iter(unused.into_iter().map(Ok::<_, RegistryError>))
            .try_filter_map(
                |file| async move { Ok(self.storage.remove(&file).await?.then_some(file)) },
            )
            .try_collect()
            .await?;
        for file in &deleted {
            release_file::Entity::delete_many()
                .filter(release_file::Column::File.eq(file.to_string()))
                .exec(&transaction)
                .await?;
        }
        transaction.commit().await?;
        Ok((deleted.len(), total - deleted.len()))
    }

    /// Accept no releases and owners for a name, or accept them again if there is no `reason`.
    pub async fn block(&self, name: &str, reason: Option<&str>) -> Result<(), RegistryError> {
        let work = find_work(&self.db, name).await?;
        set_block(&self.db, &work, reason).await
    }

    /// Check a request of a new owner, who signed it, and tell what it would change.
    pub async fn check_reset(&self, envelope: &Envelope) -> Result<OwnerReset, RegistryError> {
        self.next_reset(&self.db, envelope)
            .await
            .map(|(_, _, reset)| reset)
    }

    /// Give a name to the owner who signed the request.
    pub async fn reset_owner(&self, envelope: &Envelope) -> Result<OwnerReset, RegistryError> {
        let transaction = self.db.begin().await?;
        let (work, position, reset) = self.next_reset(&transaction, envelope).await?;
        add_name_record(&transaction, &work, position, envelope).await?;
        transaction.commit().await?;
        Ok(reset)
    }

    async fn next_reset(
        &self,
        db: &impl ConnectionTrait,
        envelope: &Envelope,
    ) -> Result<(work::Model, i32, OwnerReset), RegistryError> {
        let record = envelope.open::<NameRecord>()?.parse_unverified()?;
        if !record.reset {
            return Err(RegistryError::NoReset);
        }
        check_time(&record.created_at)?;
        // The lock orders this after a record that the owner publishes at the same time.
        let work = lock_work(db, &record.name).await?;
        let last = latest_record(db, work.id)
            .await?
            .ok_or_else(|| RegistryError::NoStoredRecord(work.name.clone()))?;
        let position = last.position + 1;
        let latest = trusted_history(&work.name, last)?;
        if record.previous != Some(latest.owner()) {
            return Err(RegistryError::RecordNotLatest {
                name: record.name,
                latest: latest.owner(),
            });
        }
        latest.check_next(&self.url, envelope)?;
        let reset = OwnerReset {
            name: record.name,
            old_keys: latest
                .keys(&latest.owner())
                .map(<[PublicKey]>::to_vec)
                .unwrap_or_default(),
            new_keys: record.keys,
            blocked: work.blocked_reason.clone(),
        };
        Ok((work, position, reset))
    }
}

async fn set_block(
    db: &impl ConnectionTrait,
    work: &work::Model,
    reason: Option<&str>,
) -> Result<(), RegistryError> {
    work::Entity::update_many()
        .col_expr(
            work::Column::BlockedReason,
            Expr::value(reason.map(str::to_string)),
        )
        .filter(work::Column::Id.eq(work.id))
        .exec(db)
        .await?;
    Ok(())
}
