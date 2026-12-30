//! Protection against automatic registrations and against too much data
//!
//! See ADR-0009.

use crate::confirm::{
    failure_page, question_page, success_page, Confirmation, Link, Policy, Turnstile,
};
use crate::entity::{agreement, confirmed_key, pause, policy, release, release_file, work};
use crate::error::RegistryError;
use crate::registry::Registry;
use crate::throttle::{network, Action, Upload};
use actix_web::dev::Payload;
use actix_web::{web, FromRequest, HttpRequest};
use chrono::Utc;
use mmmpm_common::api::KeyStatus;
use mmmpm_common::confirmation::ConfirmationRequest;
use mmmpm_common::crypto::PublicKey;
use mmmpm_common::release::Artifact;
use sea_orm::sea_query::OnConflict;
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, DbBackend, EntityTrait, QueryFilter,
    QuerySelect, QueryTrait, Statement,
};
use std::collections::BTreeMap;
use std::future::{ready, Ready};
use std::net::{IpAddr, SocketAddr};

/// Settings against misuse of the registry
#[derive(Debug, Clone)]
pub struct Protection {
    /// Check for new keys. Without it, every key can register names.
    pub turnstile: Option<Turnstile>,
    /// Rules to which every key has to agree before it publishes
    pub policy: Option<Policy>,
    /// Whether a proxy in front of the server sets `X-Forwarded-For`. Without a proxy, everyone
    /// could write any address there.
    pub trust_proxy: bool,
    /// Largest size of all files of a package in bytes
    pub package_total: u64,
    /// Largest size of all files of the registry in bytes
    pub registry_total: u64,
}

impl Default for Protection {
    fn default() -> Self {
        Self {
            turnstile: None,
            policy: None,
            trust_proxy: false,
            package_total: 10 * 1024 * 1024 * 1024,
            registry_total: 100 * 1024 * 1024 * 1024,
        }
    }
}

const REGISTRY_TOTAL: &str = "SELECT COALESCE(SUM(size), 0)::bigint AS total \
    FROM (SELECT DISTINCT file, size FROM release_files) AS files";

/// Shows that a request which can change something was counted for the address of its sender
///
/// As the first argument of a handler, it is checked before the server reads the body.
pub struct Admitted;

impl FromRequest for Admitted {
    type Error = RegistryError;
    type Future = Ready<Result<Self, RegistryError>>;

    fn from_request(request: &HttpRequest, _: &mut Payload) -> Self::Future {
        ready(
            request
                .app_data::<web::Data<Registry>>()
                .map_or(Ok(()), |registry| registry.admit(request))
                .map(|()| Self),
        )
    }
}

impl Registry {
    fn admit(&self, request: &HttpRequest) -> Result<(), RegistryError> {
        self.sender(request).map_or(Ok(()), |sender| {
            self.count(Action::Request, &network(sender))
        })
    }

    /// Address of the computer that sent a request
    fn sender(&self, request: &HttpRequest) -> Option<IpAddr> {
        let peer = request.peer_addr().map(|address| address.ip());
        let forwarded = || {
            // The proxy adds the address that it sees at the end.
            let header = request.headers().get_all("x-forwarded-for").last()?;
            parse_address(header.to_str().ok()?.rsplit(',').next()?.trim())
        };
        self.protection
            .trust_proxy
            .then(forwarded)
            .flatten()
            .or(peer)
    }

    pub(crate) fn count(&self, action: Action, who: &str) -> Result<(), RegistryError> {
        self.throttle
            .take(action, who)
            .map_err(|wait| RegistryError::RateLimited(wait.as_secs() + 1))
    }

    /// Reserve a place for receiving a release that was checked.
    pub fn start_upload(&self, name: &str, request: &HttpRequest) -> Result<Upload, RegistryError> {
        let upload = self
            .throttle
            .start_upload(name, self.sender(request).map(network))
            .ok_or(RegistryError::TooManyUploads)?;
        self.count(Action::Release, name).map(|()| upload)
    }

    pub fn policy(&self) -> Option<&Policy> {
        self.protection.policy.as_ref()
    }

    /// Page on which a person confirms a key, or `None` if that is not necessary
    pub async fn confirmation_page(&self, link: &Link) -> Result<Option<String>, RegistryError> {
        let status = self.key_status(&link.key).await?;
        if status.confirmed && status.agreed {
            return Ok(None);
        }
        check_not_paused(&self.db).await?;
        self.check_link(link)?;
        Ok(Some(self.question(link, status)))
    }

    /// Check that the owner of the key created the address of the page. Otherwise, someone else
    /// who knows the public key could agree to the policy.
    fn check_link(&self, link: &Link) -> Result<(), RegistryError> {
        ConfirmationRequest::new(
            self.url.clone(),
            link.key,
            self.policy().map(|policy| policy.digest),
        )
        .verify(&link.signature)
        .map_err(|_| RegistryError::ConfirmationLink)
    }

    /// Page with the questions that are missing for a key
    fn question(&self, link: &Link, status: KeyStatus) -> String {
        let turnstile = self.protection.turnstile.as_ref();
        question_page(
            link,
            turnstile.filter(|_| !status.confirmed),
            self.policy().filter(|_| !status.agreed),
        )
    }

    /// Confirm a key after a check by Turnstile, and store the agreement to the policy. Returns
    /// whether it succeeded, and the next page.
    pub async fn confirm(
        &self,
        confirmation: &Confirmation,
        request: &HttpRequest,
    ) -> Result<(bool, String), RegistryError> {
        check_not_paused(&self.db).await?;
        let link = &confirmation.link;
        self.check_link(link)?;
        let key = &link.key;
        let status = self.key_status(key).await?;
        let policy = self.policy().filter(|_| !status.agreed);
        let failure = || Ok((false, failure_page(link)));
        if policy.is_some() && confirmation.agree.is_none() {
            return failure();
        }
        // Without Turnstile, the key is not stored as confirmed. It would stay so after the
        // operator turns Turnstile on.
        if let Some(turnstile) = self
            .protection
            .turnstile
            .as_ref()
            .filter(|_| !status.confirmed)
        {
            let address = self.sender(request).map(|address| address.to_string());
            if !turnstile
                .verify(&confirmation.token, address.as_deref())
                .await?
            {
                return failure();
            }
            self.confirm_key(key).await?;
        }
        if let Some(policy) = policy {
            self.agree(link, policy).await?;
        }
        Ok((true, success_page()))
    }

    async fn agree(&self, link: &Link, policy: &Policy) -> Result<(), RegistryError> {
        let now = Utc::now();
        policy::Entity::insert(policy::ActiveModel {
            digest: Set(policy.digest.to_string()),
            text: Set(policy.text.clone()),
            created_at: Set(now.into()),
        })
        .on_conflict(OnConflict::new().do_nothing().to_owned())
        .exec_without_returning(&self.db)
        .await?;
        agreement::Entity::insert(agreement::ActiveModel {
            key: Set(link.key.to_string()),
            version: Set(policy.version.clone()),
            policy: Set(policy.digest.to_string()),
            signature: Set(link.signature.clone()),
            created_at: Set(now.into()),
        })
        .on_conflict(OnConflict::new().do_nothing().to_owned())
        .exec_without_returning(&self.db)
        .await?;
        Ok(())
    }

    /// Check that the owner of a key agreed to the current version of the policy.
    pub(crate) async fn check_agreed(
        &self,
        db: &impl ConnectionTrait,
        key: &PublicKey,
    ) -> Result<(), RegistryError> {
        if self.has_agreed(db, key).await? {
            Ok(())
        } else {
            Err(RegistryError::PolicyNotAgreed {
                key: key.to_string(),
            })
        }
    }

    async fn has_agreed(
        &self,
        db: &impl ConnectionTrait,
        key: &PublicKey,
    ) -> Result<bool, RegistryError> {
        let Some(policy) = self.policy() else {
            return Ok(true);
        };
        let id = (key.to_string(), policy.version.clone());
        Ok(agreement::Entity::find_by_id(id).one(db).await?.is_some())
    }

    /// Let a key register names, without a check.
    pub async fn confirm_key(&self, key: &PublicKey) -> Result<(), RegistryError> {
        confirmed_key::Entity::insert(confirmed_key::ActiveModel {
            key: Set(key.to_string()),
            created_at: Set(Utc::now().into()),
        })
        .on_conflict(OnConflict::new().do_nothing().to_owned())
        .exec_without_returning(&self.db)
        .await?;
        Ok(())
    }

    /// What the registry knows about a key
    pub async fn key_status(&self, key: &PublicKey) -> Result<KeyStatus, RegistryError> {
        Ok(KeyStatus {
            confirmed: self.is_confirmed(&self.db, key).await?,
            agreed: self.has_agreed(&self.db, key).await?,
            policy: self.policy().map(|policy| policy.digest),
        })
    }

    async fn is_confirmed(
        &self,
        db: &impl ConnectionTrait,
        key: &PublicKey,
    ) -> Result<bool, RegistryError> {
        Ok(self.protection.turnstile.is_none()
            || confirmed_key::Entity::find_by_id(key.to_string())
                .one(db)
                .await?
                .is_some())
    }

    /// Check that a key can register one more name now.
    pub(crate) async fn admit_new_name(
        &self,
        db: &impl ConnectionTrait,
        key: &PublicKey,
    ) -> Result<(), RegistryError> {
        check_not_paused(db).await?;
        if !self.is_confirmed(db, key).await? {
            return Err(RegistryError::KeyNotConfirmed {
                key: key.to_string(),
            });
        }
        self.check_agreed(db, key).await?;
        self.count(Action::NewName, &key.to_string())
    }

    /// Check that there is enough space for the files of a new release.
    pub(crate) async fn check_space(
        &self,
        db: &impl ConnectionTrait,
        work: &work::Model,
        artifacts: &[Artifact],
    ) -> Result<(), RegistryError> {
        let added: BTreeMap<String, u64> = artifacts
            .iter()
            .map(|artifact| (artifact.digest.to_string(), artifact.size))
            .collect();
        let visible = release::Entity::find()
            .select_only()
            .column(release::Column::Digest)
            .filter(release::Column::WorkId.eq(work.id))
            .filter(release::Column::RemovedAt.is_null())
            .into_query();
        let existing: BTreeMap<String, u64> = release_file::Entity::find()
            .filter(release_file::Column::Release.in_subquery(visible))
            .all(db)
            .await?
            .into_iter()
            .map(|row| (row.file, u64::try_from(row.size).unwrap_or_default()))
            .collect();
        // Files that several versions have count once.
        let new: u64 = added
            .iter()
            .filter(|(file, _)| !existing.contains_key(*file))
            .map(|(_, size)| size)
            .sum();
        if existing.values().sum::<u64>() + new > self.protection.package_total {
            return Err(RegistryError::PackageFull {
                name: work.name.clone(),
                limit: self.protection.package_total,
            });
        }
        let total: i64 = db
            .query_one(Statement::from_string(DbBackend::Postgres, REGISTRY_TOTAL))
            .await?
            .map(|row| row.try_get("", "total"))
            .transpose()?
            .unwrap_or_default();
        if u64::try_from(total).unwrap_or_default() + new > self.protection.registry_total {
            return Err(RegistryError::RegistryFull);
        }
        Ok(())
    }

    /// Accept no new names, releases and keys, for the given reason.
    pub async fn pause(&self, reason: &str) -> Result<(), RegistryError> {
        pause::Entity::insert(pause::ActiveModel {
            id: Set(pause::ID),
            reason: Set(reason.to_string()),
            created_at: Set(Utc::now().into()),
        })
        .on_conflict(
            OnConflict::column(pause::Column::Id)
                .update_columns([pause::Column::Reason, pause::Column::CreatedAt])
                .to_owned(),
        )
        .exec_without_returning(&self.db)
        .await?;
        Ok(())
    }

    /// End a pause.
    pub async fn resume(&self) -> Result<(), RegistryError> {
        pause::Entity::delete_many().exec(&self.db).await?;
        Ok(())
    }
}

/// Read an address, to which some proxies add the port.
fn parse_address(text: &str) -> Option<IpAddr> {
    text.parse()
        .or_else(|_| text.parse().map(|address: SocketAddr| address.ip()))
        .ok()
}

pub(crate) async fn check_not_paused(db: &impl ConnectionTrait) -> Result<(), RegistryError> {
    pause::Entity::find()
        .one(db)
        .await?
        .map_or(Ok(()), |pause| Err(RegistryError::Paused(pause.reason)))
}
