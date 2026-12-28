//! Explicit development harness and fail-closed hardware admission probe.
#[cfg(all(feature = "dev-fake", not(debug_assertions)))]
compile_error!("Development supervisor is unavailable in production builds");
mod host;
#[cfg(all(target_os = "linux", feature = "dev-fake"))]
mod isolation;
#[cfg(all(target_os = "linux", feature = "dev-fake"))]
mod journal;
#[cfg(all(target_os = "linux", feature = "dev-fake"))]
mod supervisor;

use std::process::ExitCode;
fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [cmd] if cmd == "doctor" => host::doctor(),
        #[cfg(all(target_os = "linux", feature = "dev-fake"))]
        [cmd] if matches!(cmd.as_str(), "isolated-smoke" | "recover-slots") => {
            match isolation::run(cmd == "recover-slots") {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("isolated fixture refused: {e}");
                    ExitCode::FAILURE
                }
            }
        }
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
