//! Linux-only fixture process. This binary never accepts guest code.
#[cfg(target_os = "linux")]
mod instance;
#[cfg(target_os = "linux")]
mod isolated;
#[cfg(target_os = "linux")]
mod watchdog;
#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    let result = if std::env::args().skip(1).eq(["isolated"]) {
        isolated::start()
    } else {
        instance::run()
    };
    if let Err(error) = result {
        eprintln!("runner refused: {error}");
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    }
}
#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    std::process::ExitCode::FAILURE
}
