//! Checkpoint encryption and key wrapping. Callers own scope validation,
//! canonical associated data and authorization to request key release.
mod envelope;
mod keys;
#[cfg(feature = "routing")]
pub mod route_token;

pub use envelope::DataKey;
#[cfg(any(test, feature = "development"))]
pub use keys::DevelopmentKeys;
pub use keys::KeyProvider;
