//! Host tool registration and the isolated Flash exec stream protocol.
#[cfg(target_os = "linux")]
mod registry;
#[cfg(target_os = "linux")]
pub use registry::Registry;

#[cfg(feature = "streams")]
mod limits;
#[cfg(feature = "streams")]
mod replay;
#[cfg(feature = "streams")]
mod session;
#[cfg(feature = "streams")]
pub mod stream;

#[cfg(all(test, feature = "streams"))]
#[path = "../../../tests/contract/exec-protocol/frames.rs"]
mod contract;
