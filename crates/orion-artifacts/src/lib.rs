//! Bounded artifact contracts. A digest identifies bytes, never an authorization.
mod descriptor;
mod store;

pub use descriptor::{Descriptor, Digest, MAX_BLOB, MAX_MANIFEST, MediaType};
pub use store::{Store, copy_verified, verify_stored};
