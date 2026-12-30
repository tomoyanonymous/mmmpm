//! Operations that only the operator of the registry can do
//!
//! There are no endpoints for them. They need access to the database, see ADR-0008.

use crate::entity::{release, release_file, work};
use crate::error::RegistryError;
use crate::registry::{
    add_name_record, find_work, latest_record, trusted_history, version_key, Registry,
};
use chrono::Utc;
use mmmpm_common::crypto::{Digest, PublicKey};
use mmmpm_common::dsse::Envelope;
use mmmpm_common::name_record::NameRecord;
use sea_orm::sea_query::Expr;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DbBackend, EntityTrait, QueryFilter, QuerySelect, Statement,
    TransactionTrait,
};
use semver::Version;

/// Result of removing releases
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Removal {
    pub releases: u64,
    /// Files that were deleted
    pub deleted: usize,
    /// Files that were not in the storage
    pub missing: usize,
}

/// Change of the owner of a name
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerReset {
    pub name: String,
    pub old_keys: Vec<PublicKey>,
    pub new_keys: Vec<PublicKey>,
}

/// Files that no visible release uses any more
const UNUSED_FILES: &str = "SELECT DISTINCT file FROM release_files \
    JOIN releases ON releases.digest = release_files.release \
    WHERE releases.removed_at IS NOT NULL AND NOT EXISTS (\
        SELECT 1 FROM release_files AS other \
        JOIN releases AS visible ON visible.digest = other.release \
        WHERE other.file = release_files.file AND visible.removed_at IS NULL)";

impl Registry {
    /// Remove a version, or all versions of a name, with the files that nothing else uses.
    ///
    /// A removed version cannot be published again. If all versions are removed, the name is also
    /// blocked.
    pub async fn remove(
        &self,
        name: &str,
        version: Option<&Version>,
        reason: &str,
    ) -> Result<Removal, RegistryError> {
        let transaction = self.db.begin().await?;
        // No release can start to use one of the files until the end of the transaction.
        transaction
            .execute_unprepared(&format!(
                "SELECT pg_advisory_xact_lock({})",
                Self::FILE_LOCK
            ))
            .await?;
        let work = find_work(&transaction, name).await?;
        let of_name = release::Entity::update_many()
            .col_expr(release::Column::RemovedAt, Expr::value(Utc::now()))
            .col_expr(release::Column::RemovedReason, Expr::value(reason))
            .filter(release::Column::WorkId.eq(work.id))
            .filter(release::Column::RemovedAt.is_null());
        let removed = match version {
            Some(version) => of_name.filter(release::Column::VersionKey.eq(version_key(version))),
            None => of_name,
        }
        .exec(&transaction)
        .await?
        .rows_affected;
        match version {
            Some(version) if removed == 0 => {
                return Err(RegistryError::UnknownVersion {
                    name: work.name,
                    version: version.clone(),
                })
            }
            Some(_) => {}
            None => set_block(&transaction, &work, Some(reason)).await?,
        }

        let files = transaction
            .query_all(Statement::from_string(DbBackend::Postgres, UNUSED_FILES))
            .await?
            .into_iter()
            .map(|row| {
                row.try_get::<String>("", "file")?
                    .parse()
                    .map_err(RegistryError::StoredDigest)
            })
            .collect::<Result<Vec<Digest>, RegistryError>>()?;
        // Deleted before the commit: if this fails, the operator can repeat the command.
        let mut deleted = 0;
        for file in &files {
            deleted += usize::from(self.storage.remove(file).await?);
        }
        release_file::Entity::delete_many()
            .filter(
                release_file::Column::Release.in_subquery(sea_orm::QueryTrait::into_query(
                    release::Entity::find()
                        .select_only()
                        .column(release::Column::Digest)
                        .filter(release::Column::RemovedAt.is_not_null()),
                )),
            )
            .exec(&transaction)
            .await?;
        transaction.commit().await?;
        Ok(Removal {
            releases: removed,
            deleted,
            missing: files.len() - deleted,
        })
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
        // The lock orders this after a record that the owner publishes at the same time.
        let work = work::Entity::find()
            .filter(work::Column::Name.eq(&record.name))
            .lock_exclusive()
            .one(db)
            .await?
            .ok_or_else(|| RegistryError::UnknownName(record.name.clone()))?;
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
