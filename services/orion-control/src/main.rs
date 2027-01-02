#[cfg(feature = "dev-fake")]
mod bootstrap;
#[cfg(feature = "dev-fake")]
mod config;
#[cfg(feature = "dev-postgres")]
mod persistent;
#[cfg(feature = "dev-fake")]
mod transport;
#[cfg(all(feature = "dev-fake", not(debug_assertions)))]
compile_error!("Development HTTP cannot be enabled in production");
use std::process::ExitCode;
#[derive(Debug, PartialEq)]
enum Command {
    Version,
    #[cfg(feature = "dev-fake")]
    Serve,
    #[cfg(feature = "dev-postgres")]
    Collect,
}
#[derive(Debug, PartialEq)]
struct UsageError;

fn parse(args: &[String]) -> Result<Command, UsageError> {
    match args {
        [arg] if arg == "--version" => Ok(Command::Version),
        #[cfg(feature = "dev-fake")]
        [arg] if arg == "serve" => Ok(Command::Serve),
        #[cfg(feature = "dev-postgres")]
        [arg] if arg == "collect-templates" => Ok(Command::Collect),
        _ => Err(UsageError),
    }
}

fn main() -> ExitCode {
    match parse(&std::env::args().skip(1).collect::<Vec<_>>()) {
        Ok(Command::Version) => {
            println!("orion-control {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        #[cfg(feature = "dev-fake")]
        Ok(Command::Serve) => match config::load().and_then(bootstrap::serve) {
            Ok(()) => ExitCode::SUCCESS,
            Err(reason) => {
                eprintln!("orion-control: {reason}");
                ExitCode::FAILURE
            }
        },
        #[cfg(feature = "dev-postgres")]
        Ok(Command::Collect) => match config::collect() {
            Ok(()) => ExitCode::SUCCESS,
            Err(reason) => {
                eprintln!("orion-control: {reason}");
                ExitCode::FAILURE
            }
        },
        Err(_) => {
            eprintln!("Usage: orion-control --version");
            ExitCode::from(2)
        }
    }
}

#[test]
fn explicit_version_only() {
    assert_eq!(parse(&["--version".into()]), Ok(Command::Version));
    assert_eq!(parse(&[]), Err(UsageError));
    assert!(parse(&["--version".into(), "serve".into()]).is_err());
}
