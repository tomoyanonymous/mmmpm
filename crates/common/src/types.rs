use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkId {
    pub author_pubkey: String,
    pub name: String,
}
