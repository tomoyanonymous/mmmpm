//! Signed releases

use super::Signatures;
use sea_orm::entity::prelude::*;

#[derive(Debug, Clone, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "releases")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
    pub digest: String,
    pub work_id: i64,
    #[sea_orm(column_type = "Text")]
    pub version: String,
    #[sea_orm(column_type = "Text")]
    pub version_key: String,
    pub payload: Vec<u8>,
    #[sea_orm(column_type = "JsonBinary")]
    pub signatures: Signatures,
    pub yanked: bool,
    /// Digest of the latest yank statement
    #[sea_orm(column_type = "Text", nullable)]
    pub last_yank: Option<String>,
    /// When the operator removed the release
    pub removed_at: Option<DateTimeWithTimeZone>,
    #[sea_orm(column_type = "Text", nullable)]
    pub removed_reason: Option<String>,
    pub created_at: DateTimeWithTimeZone,
}

#[derive(Debug, Clone, Copy, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
