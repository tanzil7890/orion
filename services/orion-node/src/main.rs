//! Explicit development harness and fail-closed hardware admission probe.
mod host;
#[cfg(all(target_os = "linux", feature = "dev-fake"))]
mod supervisor;

use std::process::ExitCode;
fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [cmd] if cmd == "doctor" => host::doctor(),
        #[cfg(all(target_os = "linux", feature = "dev-fake"))]
        [cmd] if cmd == "dev-smoke" => match supervisor::smoke() {
            Ok(()) => ExitCode::SUCCESS,
            Err(code) => {
                eprintln!("development runner failed: {code:?}");
                ExitCode::FAILURE
            }
        },
        _ => {
            eprintln!("Expected doctor or an enabled development command");
            ExitCode::from(2)
        }
    }
}
