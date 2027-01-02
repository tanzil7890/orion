//! Opt-in adapters. Development HTTP selects the in-memory or PostgreSQL model explicitly.
#[cfg(all(feature = "dev-reconcile", not(debug_assertions)))]
compile_error!("Activation qualification is unavailable in production builds");
#[cfg(feature = "dev-postgres")]
pub mod catalog;
#[cfg(feature = "dev-reconcile")]
pub mod wiring;
