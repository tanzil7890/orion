//! Node-local Flash supervisor for the opt-in qualification service.
#[cfg(all(feature = "dev-flash", not(debug_assertions)))]
compile_error!("Flash qualification is unavailable in production builds");
#[cfg(all(feature = "dev-flash", target_os = "linux"))]
pub mod flash;
