//! Host-side capability boundary. No KVM, node token, route signing key or raw guest access.
#![forbid(unsafe_code)]
#[cfg(not(target_os = "linux"))]
fn main() {
    std::process::exit(1)
}
#[cfg(target_os = "linux")]
mod calls;
#[cfg(any(target_os = "linux", all(test, unix)))]
mod managed;
#[cfg(target_os = "linux")]
mod service;
#[cfg(target_os = "linux")]
mod store;
#[cfg(target_os = "linux")]
fn main() -> std::io::Result<()> {
    if !cfg!(debug_assertions) {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    service::start()
}
