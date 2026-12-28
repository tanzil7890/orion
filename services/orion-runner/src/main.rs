//! Linux-only fixture process. This binary never accepts guest code.
#[cfg(target_os = "linux")]
mod instance;
#[cfg(target_os = "linux")]
mod watchdog;
#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    if instance::run().is_ok() {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}
#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    std::process::ExitCode::FAILURE
}
