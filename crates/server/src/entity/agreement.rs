//! Agreements of authors to the policy of the registry

use sea_orm::entity::prelude::*;

#[derive(Debug, Clone, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "agreements")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
    pub key: String,
    #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
    pub version: String,
    /// Digest of the text that the author saw
    #[sea_orm(column_type = "Text")]
    pub policy: String,
    /// Signature of the author under a `ConfirmationRequest` with this text
    #[sea_orm(column_type = "Text")]
    pub signature: String,
    pub created_at: DateTimeWithTimeZone,
}

#[derive(Debug, Clone, Copy, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
