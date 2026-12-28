//! mmmpm registry server
//!
//! The server accepts signed name records and releases, verifies them, and keeps the exact bytes
//! that were signed. Clients verify everything again, so they do not depend on these checks.

mod entity;
mod error;
mod registry;
mod routes;

pub use error::{with_sources, RegistryError};
pub use registry::{Registry, Stored};
pub use routes::configure;
