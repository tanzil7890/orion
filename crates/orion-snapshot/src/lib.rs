//! Signed checkpoint metadata and opt-in one-use local storage for the broker.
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

#[cfg(any(test, feature = "local"))]
mod commit;
#[cfg(any(test, feature = "local"))]
mod eligibility;
#[cfg(any(test, feature = "local"))]
mod local;
#[cfg(any(test, feature = "local"))]
mod restore;
#[cfg(any(test, feature = "local"))]
pub use {
    eligibility::{CheckpointContext, SafePoint},
    local::Lineage,
    restore::RestoreCheck,
};

#[cfg(all(test, unix))]
#[path = "../../../tests/benchmarks/snapshot_restore.rs"]
mod snapshot_restore;

#[cfg(all(test, unix))]
#[path = "../../../tests/integration/snapshot-roundtrip/encrypted.rs"]
mod encrypted;
