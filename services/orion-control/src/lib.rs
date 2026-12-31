//! Opt-in adapters. The development HTTP service has its own in-memory writer.
#[cfg(all(feature = "dev-reconcile", not(debug_assertions)))]
compile_error!("Activation qualification is unavailable in production builds");
#[cfg(feature = "dev-reconcile")]
pub mod wiring;
