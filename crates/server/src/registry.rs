//! Checks and storage of published data

use crate::entity::{name_record, release, release_file, work, yank, Signatures};
use crate::error::RegistryError;
use crate::protection::{check_not_paused, Protection};
use crate::storage::{path, Storage, StoredFile};
use crate::throttle::{Action, Throttle};
use crate::upload::ReceivedFiles;
use chrono::{DateTime, Utc};
use mmmpm_common::api::{Limits, ReleaseSummary, Work};
use mmmpm_common::crypto::{Digest, PublicKey};
use mmmpm_common::dsse::Envelope;
use mmmpm_common::name_record::{InvalidRecord, NameHistory, NameRecord};
use mmmpm_common::release::{Release, VerifiedRelease};
use mmmpm_common::yank::Yank;
use mmmpm_common::{module_name, validate_package_name};
use sea_orm::prelude::DateTimeWithTimeZone;
use sea_orm::sea_query::OnConflict;
use sea_orm::{
    ActiveModelTrait, ActiveValue::NotSet, ActiveValue::Set, ColumnTrait, ConnectionTrait, DbConn,
    EntityTrait, QueryFilter, QueryOrder, QuerySelect, TransactionTrait,
};
use semver::{BuildMetadata, Version};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Largest size of a signed name record or yank statement in bytes
const MAX_STATEMENT_SIZE: usize = 16 * 1024;

/// Result of the check of a name record
enum RecordCheck {
    Before,
    /// First record of a name, signed with this key
    First(PublicKey),
    /// Record that belongs at this position of the chain
    Next(i32),
}

/// Whether published data was new
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stored {
    /// The data was added.
    New(Digest),
    /// The same payload was published before, for example by a client that lost the answer.
    Before(Digest),
}

/// Result of checking a release before its files are received
#[derive(Debug)]
pub enum ReleaseCheck {
    /// The files can be sent.
    New(Box<VerifiedRelease>),
    /// The same payload was published before.
    Before(Digest),
}

/// Way to download a file
pub enum Download {
    /// The client has to load it from this URL.
    Redirect(String),
    File(StoredFile),
}

/// Registry with its database and its files
#[derive(Debug, Clone)]
pub struct Registry {
    pub(crate) db: DbConn,
    pub(crate) url: String,
    pub(crate) storage: Storage,
    limits: Limits,
    download_url: Option<String>,
    pub(crate) protection: Protection,
    pub(crate) throttle: Arc<Throttle>,
}

impl Registry {
    /// Lock in the database between publishing releases (shared) and deleting files (exclusive)
    pub(crate) const FILE_LOCK: i64 = 0x6d6d_6d70_6d01;

    /// Registry whose name records have to contain `url`.
    pub fn new(db: DbConn, url: impl Into<String>, storage: Storage) -> Self {
        Self {
            db,
            url: url.into(),
            storage,
            limits: Limits::default(),
            download_url: None,
            protection: Protection::default(),
            throttle: Arc::default(),
        }
    }

    /// Change the size limits.
    pub fn with_limits(self, limits: Limits) -> Self {
        Self { limits, ..self }
    }

    /// Change the settings against misuse.
    pub fn with_protection(self, protection: Protection) -> Self {
        Self { protection, ..self }
    }

    /// Let clients download files from `url`, a public address of the storage.
    pub fn with_download_url(self, url: impl Into<String>) -> Self {
        Self {
            download_url: Some(url.into().trim_end_matches('/').to_string()),
            ..self
        }
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// Check that the database answers.
    pub async fn ping(&self) -> Result<(), RegistryError> {
        Ok(self.db.ping().await?)
    }

    /// Register a name, or pass it on to other keys.
    pub async fn publish_name_record(&self, envelope: &Envelope) -> Result<Stored, RegistryError> {
        check_statement_size(envelope)?;
        let opened = envelope.open::<NameRecord>()?;
        let digest = opened.digest();
        check_key_hints(envelope)?;
        let record = opened.parse_unverified()?;
        validate_package_name(&record.name)?;
        check_time(&record.created_at)?;
        // Verification accepts a reset without a signature of the owner, because only the
        // operator can have added it. It must never come from a request.
        if record.reset {
            return Err(RegistryError::ResetForbidden);
        }

        // Checked before the name is locked too, so that requests without a valid signature cannot
        // wait for the lock and use up the connections to the database.
        if let Some(work) = work::Entity::find()
            .filter(work::Column::Name.eq(&record.name))
            .one(&self.db)
            .await?
        {
            self.check_name_record(&self.db, &work, envelope).await?;
        }

        // An error drops the transaction, and with it the new row for the name.
        let transaction = self.db.begin().await?;
        let work = claim_name(&transaction, &record.name).await?;
        if work.name != record.name {
            return Err(RegistryError::ModuleTaken {
                requested: record.name,
                existing: work.name,
            });
        }
        let position = match self
            .check_name_record(&transaction, &work, envelope)
            .await?
        {
            RecordCheck::Before => return Ok(Stored::Before(digest)),
            RecordCheck::First(key) => {
                self.admit_new_name(&transaction, &key).await?;
                0
            }
            RecordCheck::Next(position) => {
                self.count(Action::NextNameRecord, &work.name)?;
                position
            }
        };
        add_name_record(&transaction, &work, position, envelope).await?;
        transaction.commit().await?;
        Ok(Stored::New(digest))
    }

    async fn check_name_record(
        &self,
        db: &impl ConnectionTrait,
        work: &work::Model,
        envelope: &Envelope,
    ) -> Result<RecordCheck, RegistryError> {
        check_not_blocked(work)?;
        let opened = envelope.open::<NameRecord>()?;
        if name_record::Entity::find_by_id(opened.digest().to_string())
            .one(db)
            .await?
            .is_some()
        {
            return Ok(RecordCheck::Before);
        }
        let record = opened.parse_unverified()?;
        let Some(last) = latest_record(db, work.id).await? else {
            NameHistory::verify(&self.url, &record.name, std::slice::from_ref(envelope))?;
            return opened.signer(&record.keys).map(RecordCheck::First).ok_or(
                RegistryError::NextNameRecord(InvalidRecord::NotSignedByNewKey),
            );
        };
        let position = last.position + 1;
        let latest = trusted_history(&work.name, last)?;
        match record.previous {
            None => Err(RegistryError::NameTaken(record.name)),
            Some(previous) if previous != latest.owner() => Err(RegistryError::RecordNotLatest {
                name: record.name,
                latest: latest.owner(),
            }),
            Some(_) => {
                latest.check_next(&self.url, envelope)?;
                Ok(RecordCheck::Next(position))
            }
        }
    }

    /// Check everything about a release except its files.
    pub async fn check_release(&self, envelope: &Envelope) -> Result<ReleaseCheck, RegistryError> {
        let work = find_work(&self.db, &release_name(envelope)?).await?;
        self.check_release_of(&self.db, &work, envelope).await
    }

    /// Add a release of a registered name with its files.
    pub async fn publish_release(
        &self,
        envelope: &Envelope,
        files: ReceivedFiles,
    ) -> Result<Stored, RegistryError> {
        let name = release_name(envelope)?;
        let transaction = self.db.begin().await?;
        // Until the commit, the operator cannot delete files that this release shares.
        transaction
            .execute_unprepared(&format!(
                "SELECT pg_advisory_xact_lock_shared({})",
                Self::FILE_LOCK
            ))
            .await?;
        // The lock keeps the owner and the versions of the name unchanged until the commit. They
        // may have changed while the files were sent, so the release is checked again.
        let work = lock_work(&transaction, &name).await?;
        let verified = match self.check_release_of(&transaction, &work, envelope).await? {
            ReleaseCheck::Before(digest) => return Ok(Stored::Before(digest)),
            ReleaseCheck::New(verified) => verified,
        };
        // Stored before the commit, so that a visible release always has its files, and after the
        // check, so that a refused release does not bring back files that were removed.
        self.store(&files).await?;
        let version = &verified.release().version;
        release::ActiveModel {
            digest: Set(verified.digest().to_string()),
            work_id: Set(work.id),
            version: Set(version.to_string()),
            version_key: Set(version_key(version)),
            payload: Set(envelope.open::<Release>()?.payload().to_vec()),
            signatures: Set(Signatures(envelope.signatures.clone())),
            yanked: Set(false),
            last_yank: Set(None),
            removed_at: Set(None),
            removed_reason: Set(None),
            created_at: Set(Utc::now().into()),
        }
        .insert(&transaction)
        .await?;
        add_release_files(&transaction, &verified).await?;
        transaction.commit().await?;
        Ok(Stored::New(verified.digest()))
    }

    async fn store(&self, files: &ReceivedFiles) -> Result<(), RegistryError> {
        for (digest, path) in &files.0 {
            let file = std::fs::File::open(path).map_err(RegistryError::TemporaryFile)?;
            self.storage.add(digest, file).await?;
        }
        Ok(())
    }

    /// Withdraw a release, or allow it again.
    pub async fn publish_yank(&self, envelope: &Envelope) -> Result<Stored, RegistryError> {
        check_statement_size(envelope)?;
        check_key_hints(envelope)?;
        let opened = envelope.open::<Yank>()?;
        let digest = opened.digest();
        let claimed = opened.parse_unverified().map_err(RegistryError::Yank)?;
        validate_package_name(&claimed.name)?;
        check_time(&claimed.created_at)?;

        // Before the lock too, for the same reason as for name records
        let work = find_work(&self.db, &claimed.name).await?;
        check_yank(&self.db, &work, envelope).await?;

        let transaction = self.db.begin().await?;
        let work = lock_work(&transaction, &claimed.name).await?;
        let Some((statement, release)) = check_yank(&transaction, &work, envelope).await? else {
            return Ok(Stored::Before(digest));
        };
        self.count(Action::Yank, &work.name)?;

        yank::ActiveModel {
            digest: Set(digest.to_string()),
            release: Set(release.digest.clone()),
            payload: Set(opened.payload().to_vec()),
            signatures: Set(Signatures(envelope.signatures.clone())),
            created_at: Set(Utc::now().into()),
        }
        .insert(&transaction)
        .await?;
        release::ActiveModel {
            yanked: Set(statement.yanked),
            last_yank: Set(Some(digest.to_string())),
            ..release.into()
        }
        .update(&transaction)
        .await?;
        transaction.commit().await?;
        Ok(Stored::New(digest))
    }

    async fn check_release_of(
        &self,
        db: &impl ConnectionTrait,
        work: &work::Model,
        envelope: &Envelope,
    ) -> Result<ReleaseCheck, RegistryError> {
        let opened = envelope.open::<Release>()?;
        let digest = opened.digest();
        if let Some(existing) = release::Entity::find_by_id(digest.to_string())
            .one(db)
            .await?
        {
            check_not_removed(&work.name, &existing)?;
            return Ok(ReleaseCheck::Before(digest));
        }
        check_not_blocked(work)?;
        check_not_paused(db).await?;
        let history = current_owner(db, work).await?;
        if opened.parse_unverified()?.name_record != history.owner() {
            return Err(RegistryError::OwnerNotLatest {
                name: work.name.clone(),
                latest: history.owner(),
            });
        }
        let verified = VerifiedRelease::verify(envelope, &history)?;
        let release = verified.release();
        check_time(&release.created_at)?;
        self.limits.check(&release.artifacts)?;
        check_dependencies(db, release).await?;
        self.check_space(db, work, &release.artifacts).await?;
        // The verification found one of the keys of the owner.
        if let Some(key) = opened.signer(history.keys(&history.owner()).unwrap_or_default()) {
            self.check_agreed(db, &key).await?;
        }

        let same_version = release::Entity::find()
            .filter(release::Column::WorkId.eq(work.id))
            .filter(release::Column::VersionKey.eq(version_key(&release.version)))
            .one(db)
            .await?;
        match same_version {
            Some(existing) => Err(RegistryError::VersionExists {
                name: work.name.clone(),
                existing: parse_version(&existing.version)?,
            }),
            None => Ok(ReleaseCheck::New(Box::new(verified))),
        }
    }

    /// Way to download a file.
    pub async fn download(&self, digest: &Digest) -> Result<Download, RegistryError> {
        match &self.download_url {
            Some(url) => Ok(Download::Redirect(format!("{url}/{}", path(digest)))),
            None => self
                .storage
                .get(digest)
                .await?
                .map(Download::File)
                .ok_or(RegistryError::UnknownFile(*digest)),
        }
    }

    /// Releases and owner of a name.
    pub async fn work(&self, name: &str) -> Result<Work, RegistryError> {
        let work = find_work(&self.db, name).await?;
        let owner = name_record::Entity::find()
            .select_only()
            .column(name_record::Column::Digest)
            .filter(name_record::Column::WorkId.eq(work.id))
            .order_by_desc(name_record::Column::Position)
            .into_tuple::<String>()
            .one(&self.db)
            .await?
            .ok_or_else(|| RegistryError::NoStoredRecord(work.name.clone()))
            .and_then(|digest| parse_digest(&digest))?;
        // The payloads can be large, so only the columns for the summary are loaded.
        let releases = release::Entity::find()
            .select_only()
            .columns([
                release::Column::Version,
                release::Column::Digest,
                release::Column::CreatedAt,
                release::Column::Yanked,
                release::Column::LastYank,
            ])
            .filter(release::Column::WorkId.eq(work.id))
            .filter(release::Column::RemovedAt.is_null())
            .into_tuple::<(String, String, DateTimeWithTimeZone, bool, Option<String>)>()
            .all(&self.db)
            .await?
            .into_iter()
            .map(|(version, digest, created_at, yanked, last_yank)| {
                Ok(ReleaseSummary {
                    version: parse_version(&version)?,
                    digest: parse_digest(&digest)?,
                    created_at: created_at.to_rfc3339(),
                    yanked,
                    last_yank: last_yank.as_deref().map(parse_digest).transpose()?,
                })
            })
            .collect::<Result<Vec<_>, RegistryError>>()?;
        Ok(Work {
            name: work.name,
            owner,
            releases: sorted_by_version(releases),
        })
    }

    /// All records of a name, from the first to the latest.
    pub async fn name_records(&self, name: &str) -> Result<Vec<Envelope>, RegistryError> {
        let work = find_work(&self.db, name).await?;
        name_records(&self.db, work.id).await.map(record_envelopes)
    }

    /// Release with its signatures.
    pub async fn release(&self, digest: &Digest) -> Result<Envelope, RegistryError> {
        let row = release::Entity::find_by_id(digest.to_string())
            .one(&self.db)
            .await?
            .ok_or(RegistryError::UnknownRelease(*digest))?;
        let envelope = row.signatures.clone().envelope::<Release>(&row.payload);
        check_not_removed(&release_name(&envelope)?, &row)?;
        Ok(envelope)
    }
}

/// Name of a release that is not verified yet, to find the keys that have to sign it
fn release_name(envelope: &Envelope) -> Result<String, RegistryError> {
    check_key_hints(envelope)?;
    let name = envelope.open::<Release>()?.parse_unverified()?.name;
    validate_package_name(&name)?;
    Ok(name)
}

/// Find or add the row for a name and lock it.
///
/// The row can have another name with the same mimium module. If two authors claim a name at the
/// same time, the second one waits here until the first one is finished.
async fn claim_name(db: &impl ConnectionTrait, name: &str) -> Result<work::Model, RegistryError> {
    work::Entity::insert(work::ActiveModel {
        id: NotSet,
        name: Set(name.to_string()),
        module_name: Set(module_name(name)),
        blocked_reason: Set(None),
        created_at: Set(Utc::now().into()),
    })
    .on_conflict(OnConflict::new().do_nothing().to_owned())
    .exec_without_returning(db)
    .await?;
    work::Entity::find()
        .filter(work::Column::ModuleName.eq(module_name(name)))
        .lock_exclusive()
        .one(db)
        .await?
        .ok_or_else(|| RegistryError::UnknownName(name.to_string()))
}

/// Find a registered name, and keep others from changing it until the end of the transaction.
pub(crate) async fn lock_work(
    db: &impl ConnectionTrait,
    name: &str,
) -> Result<work::Model, RegistryError> {
    work::Entity::find()
        .filter(work::Column::Name.eq(name))
        .lock_exclusive()
        .one(db)
        .await?
        .ok_or_else(|| RegistryError::UnknownName(name.to_string()))
}

pub(crate) async fn find_work(
    db: &impl ConnectionTrait,
    name: &str,
) -> Result<work::Model, RegistryError> {
    validate_package_name(name)?;
    work::Entity::find()
        .filter(work::Column::Name.eq(name))
        .one(db)
        .await?
        .ok_or_else(|| RegistryError::UnknownName(name.to_string()))
}

/// Add the next record to the chain of a name, after it was checked.
pub(crate) async fn add_name_record(
    db: &impl ConnectionTrait,
    work: &work::Model,
    position: i32,
    envelope: &Envelope,
) -> Result<(), RegistryError> {
    let opened = envelope.open::<NameRecord>()?;
    check_key_hints(envelope)?;
    name_record::ActiveModel {
        digest: Set(opened.digest().to_string()),
        work_id: Set(work.id),
        position: Set(position),
        payload: Set(opened.payload().to_vec()),
        signatures: Set(Signatures(envelope.signatures.clone())),
        created_at: Set(Utc::now().into()),
    }
    .insert(db)
    .await?;
    Ok(())
}

/// Remember which files a release uses, so that they are not deleted with another one.
async fn add_release_files(
    db: &impl ConnectionTrait,
    verified: &VerifiedRelease,
) -> Result<(), RegistryError> {
    // The size is limited, so it always fits.
    let sizes: BTreeMap<String, i64> = verified
        .release()
        .artifacts
        .iter()
        .map(|artifact| {
            let size = i64::try_from(artifact.size).unwrap_or(i64::MAX);
            (artifact.digest.to_string(), size)
        })
        .collect();
    let rows = sizes
        .into_iter()
        .map(|(file, size)| release_file::ActiveModel {
            release: Set(verified.digest().to_string()),
            file: Set(file),
            size: Set(size),
        });
    release_file::Entity::insert_many(rows)
        .exec_without_returning(db)
        .await?;
    Ok(())
}

fn check_not_blocked(work: &work::Model) -> Result<(), RegistryError> {
    work.blocked_reason.as_ref().map_or(Ok(()), |reason| {
        Err(RegistryError::Blocked {
            name: work.name.clone(),
            reason: reason.clone(),
        })
    })
}

fn check_not_removed(name: &str, release: &release::Model) -> Result<(), RegistryError> {
    if release.removed_at.is_some() {
        Err(RegistryError::Removed {
            name: name.to_string(),
            version: release.version.clone(),
            reason: release.removed_reason.clone().unwrap_or_default(),
        })
    } else {
        Ok(())
    }
}

/// Latest name record of a name
/// Check a yank statement, and find its release. Returns `None` if it was published before.
async fn check_yank(
    db: &impl ConnectionTrait,
    work: &work::Model,
    envelope: &Envelope,
) -> Result<Option<(Yank, release::Model)>, RegistryError> {
    let opened = envelope.open::<Yank>()?;
    if yank::Entity::find_by_id(opened.digest().to_string())
        .one(db)
        .await?
        .is_some()
    {
        return Ok(None);
    }
    check_not_blocked(work)?;
    let owner = current_owner(db, work).await?;
    let claimed = opened.parse_unverified().map_err(RegistryError::Yank)?;
    if claimed.name_record != owner.owner() {
        return Err(RegistryError::OwnerNotLatest {
            name: work.name.clone(),
            latest: owner.owner(),
        });
    }
    let statement = opened
        .verify(owner.keys(&owner.owner()).unwrap_or_default())
        .map_err(RegistryError::Yank)?;
    let release = release::Entity::find_by_id(statement.release.to_string())
        .filter(release::Column::WorkId.eq(work.id))
        .one(db)
        .await?
        .ok_or(RegistryError::UnknownRelease(statement.release))?;
    check_not_removed(&work.name, &release)?;
    if release.last_yank != statement.previous.map(|previous| previous.to_string()) {
        return Err(RegistryError::YankNotLatest);
    }
    Ok(Some((statement, release)))
}

/// Check the size of a payload without files. Everyone reads all name records of a package, so
/// they have to stay small.
fn check_statement_size(envelope: &Envelope) -> Result<(), RegistryError> {
    let size = serde_json::to_vec(envelope).map_or(usize::MAX, |json| json.len());
    if size > MAX_STATEMENT_SIZE {
        return Err(RegistryError::Request(format!(
            "The envelope has more than {MAX_STATEMENT_SIZE} bytes"
        )));
    }
    Ok(())
}

async fn current_owner(
    db: &impl ConnectionTrait,
    work: &work::Model,
) -> Result<NameHistory, RegistryError> {
    latest_record(db, work.id)
        .await?
        .ok_or_else(|| RegistryError::NoStoredRecord(work.name.clone()))
        .and_then(|last| trusted_history(&work.name, last))
}

pub(crate) async fn latest_record(
    db: &impl ConnectionTrait,
    work_id: i64,
) -> Result<Option<name_record::Model>, RegistryError> {
    Ok(name_record::Entity::find()
        .filter(name_record::Column::WorkId.eq(work_id))
        .order_by_desc(name_record::Column::Position)
        .one(db)
        .await?)
}

/// History with only the latest record. It was verified before it was stored, so the cost of a
/// request does not grow with the number of rotations.
pub(crate) fn trusted_history(
    name: &str,
    latest: name_record::Model,
) -> Result<NameHistory, RegistryError> {
    let envelope = latest.signatures.envelope::<NameRecord>(&latest.payload);
    NameHistory::from_trusted_latest(name, &envelope).map_err(RegistryError::StoredRecord)
}

async fn name_records(
    db: &impl ConnectionTrait,
    work_id: i64,
) -> Result<Vec<name_record::Model>, RegistryError> {
    Ok(name_record::Entity::find()
        .filter(name_record::Column::WorkId.eq(work_id))
        .order_by_asc(name_record::Column::Position)
        .all(db)
        .await?)
}

fn record_envelopes(rows: Vec<name_record::Model>) -> Vec<Envelope> {
    rows.into_iter()
        .map(|row| row.signatures.envelope::<NameRecord>(&row.payload))
        .collect()
}

/// Check that all dependencies are registered. Otherwise someone else could register the name
/// later, and the release would load their code.
async fn check_dependencies(
    db: &impl ConnectionTrait,
    release: &Release,
) -> Result<(), RegistryError> {
    let names = release.dependencies.iter().map(|dep| dep.name.as_str());
    let registered: BTreeSet<String> = work::Entity::find()
        .filter(work::Column::Name.is_in(names.clone()))
        .all(db)
        .await?
        .into_iter()
        .map(|work| work.name)
        .collect();
    names
        .into_iter()
        .find(|name| !registered.contains(*name))
        .map_or(Ok(()), |name| {
            Err(RegistryError::UnknownDependency(name.to_string()))
        })
}

/// Check the only text of an envelope that is not signed. PostgreSQL cannot store a null character.
fn check_key_hints(envelope: &Envelope) -> Result<(), RegistryError> {
    if envelope
        .signatures
        .iter()
        .any(|signature| signature.keyid.contains('\0'))
    {
        Err(RegistryError::Request(
            "'keyid' contains a null character".to_string(),
        ))
    } else {
        Ok(())
    }
}

pub(crate) fn check_time(text: &str) -> Result<(), RegistryError> {
    DateTime::parse_from_rfc3339(text)
        .map(|_| ())
        .map_err(|_| RegistryError::CreatedAt(text.to_string()))
}

/// Version without build metadata. `1.0.0+a` and `1.0.0+b` have the same precedence, so a client
/// could not choose between them.
pub(crate) fn version_key(version: &Version) -> String {
    Version {
        build: BuildMetadata::EMPTY,
        ..version.clone()
    }
    .to_string()
}

fn sorted_by_version(releases: Vec<ReleaseSummary>) -> Vec<ReleaseSummary> {
    let mut releases = releases;
    releases.sort_by(|a, b| a.version.cmp(&b.version));
    releases
}

fn parse_digest(text: &str) -> Result<Digest, RegistryError> {
    text.parse().map_err(RegistryError::StoredDigest)
}

fn parse_version(text: &str) -> Result<Version, RegistryError> {
    text.parse().map_err(RegistryError::StoredVersion)
}
