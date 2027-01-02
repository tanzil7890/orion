//! Curated development bundles. Build workers do not receive signing keys.
//! Publication independently reproduces the manifest from trusted inputs.
#[cfg(any(feature = "dev-builder", feature = "dev-publish"))]
mod guest_artifact;
#[cfg(any(feature = "dev-builder", feature = "dev-publish"))]
mod verify;
#[cfg(any(feature = "dev-builder", feature = "dev-publish"))]
pub use guest_artifact::{assemble, read};
