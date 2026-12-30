//! Authenticated checkpoint metadata. This crate grants no restore authority.
mod cache;
mod manifest;
pub use cache::{PinnedSnapshot, cache_verified};
pub use manifest::*;

#[cfg(test)]
extern crate self as orion_snapshot;
#[cfg(test)]
#[path = "../../../tests/contract/snapshot-format/contract.rs"]
mod contract;
#[cfg(test)]
#[path = "../../../tests/contract/snapshot-format/fixture.rs"]
mod fixture;
#[cfg(test)]
#[path = "../../../tests/security/snapshot-parser/hostile.rs"]
mod hostile;
#[cfg(all(test, unix))]
#[path = "../../../tests/integration/snapshot-roundtrip/cache.rs"]
mod roundtrip;
