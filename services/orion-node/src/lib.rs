//! Node-local Flash supervisor for the opt-in qualification service.
#[cfg(all(feature = "dev-flash", not(debug_assertions)))]
compile_error!("Flash qualification is unavailable in production builds");
#[cfg(all(feature = "dev-flash", target_os = "linux"))]
pub mod flash;

#[cfg(all(feature = "dev-reconcile", not(debug_assertions)))]
compile_error!("Activation qualification is unavailable in production builds");
#[cfg(all(feature = "dev-reconcile", unix))]
pub mod activation;
#[cfg(all(feature = "dev-reconcile", unix))]
mod heartbeat;
#[cfg(all(feature = "dev-reconcile", unix))]
mod registration;

#[cfg(all(feature = "dev-template", not(debug_assertions)))]
compile_error!("Template admission is unavailable in production builds");
#[cfg(feature = "dev-template")]
pub mod template;
