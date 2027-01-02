//! Offline regional routing. No control service, database driver or VM backend.
pub mod auth;
#[cfg(any(all(target_os = "linux", feature = "dev-edge"), feature = "dev-remote"))]
mod client;
pub mod directory;
mod limits;
pub mod metrics;
pub mod node;
pub mod proxy;
#[cfg(feature = "dev-remote")]
pub mod remote;
#[cfg(all(feature = "dev-edge", any(target_os = "linux", feature = "dev-remote")))]
#[path = "remote/wire.rs"]
mod wire;
#[cfg(all(feature = "dev-edge", not(debug_assertions)))]
compile_error!("Edge qualification is unavailable in production builds");
#[cfg(all(target_os = "linux", feature = "dev-edge"))]
pub mod transport;

pub use orion_crypto::route_token::{Binding, Claims, Update, Verifier};
pub use orion_exec::stream::{Batch, Frame, Input, Output};
use serde::{Deserialize, Serialize};

/// Both fields are credentials or carry client-private data. Never derive Debug.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub token: String,
    pub frame: Frame,
}
