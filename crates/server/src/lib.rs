//! mmmpm registry server
//!
//! The server accepts signed name records and releases, verifies them, and keeps the exact bytes
//! that were signed. Clients verify everything again, so they do not depend on these checks.

mod entity;
mod error;
mod operator;
mod registry;
mod routes;
mod storage;
mod upload;

pub use error::{with_sources, RegistryError};
pub use mmmpm_common::api::Limits;
pub use operator::{OwnerReset, Removal};
pub use registry::{Registry, Stored};
pub use routes::configure;
pub use storage::{Storage, StorageError};
pub use upload::ReceivedFiles;
