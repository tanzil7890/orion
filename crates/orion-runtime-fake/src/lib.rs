//! Development-only model. No host execution or persistence.
#[cfg(not(debug_assertions))]
compile_error!("Model runtime is unavailable in production builds");
mod backend;
mod faults;
pub use backend::Fake;
pub use faults::Fault;
