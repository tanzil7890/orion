use std::process::ExitCode;
#[derive(Debug, PartialEq)]
enum Command {
    Version,
}
#[derive(Debug, PartialEq)]
struct UsageError;

fn parse(args: &[String]) -> Result<Command, UsageError> {
    match args {
        [arg] if arg == "--version" => Ok(Command::Version),
        _ => Err(UsageError),
    }
}

fn main() -> ExitCode {
    match parse(&std::env::args().skip(1).collect::<Vec<_>>()) {
        Ok(Command::Version) => {
            println!("orion-control {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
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
