//! Development worker only. No user-selected paths, commands or executable inputs.
#[cfg(feature = "dev-builder")]
mod build;

fn main() -> std::process::ExitCode {
    #[cfg(feature = "dev-builder")]
    {
        if let Err(code) = build::run() {
            eprintln!("Builder refused {code:?}");
            return std::process::ExitCode::FAILURE;
        }
        std::process::ExitCode::SUCCESS
    }
    #[cfg(not(feature = "dev-builder"))]
    {
        eprintln!("Orion Builder requires the isolated Linux development profile");
        std::process::ExitCode::FAILURE
    }
}
