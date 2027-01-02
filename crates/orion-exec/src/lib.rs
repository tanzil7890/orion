//! Host tool registration and the isolated Flash exec stream protocol.
#[cfg(target_os = "linux")]
mod registry;
#[cfg(target_os = "linux")]
pub use registry::Registry;

#[cfg(all(feature = "dev-replay", not(debug_assertions)))]
compile_error!("Durable replay is unavailable in production builds");
#[cfg(all(feature = "dev-replay", not(unix)))]
compile_error!("Durable replay requires a private Unix directory");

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
