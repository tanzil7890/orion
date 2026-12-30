//! Development-only native Apple Silicon host. Never linked into the service.
#![forbid(unsafe_code)]
#[cfg(not(all(target_arch = "aarch64", target_os = "macos")))]
compile_error!("The Apple host requires native ARM64 macOS.");

mod local;
use std::{
    io::{Read, Write},
    process::ExitCode,
};

// Let the parent time the interval from release through process reaping.
// The Apple hypervisor context outlives the individual sandbox handle.
fn sample(stages: [u128; 7], warm: &[u128; 100]) -> Result<(), &'static str> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "[{stages:?},{warm:?}]")
        .and_then(|()| out.flush())
        .map_err(|_| "benchmark output")?;
    let mut release = [0];
    if std::io::stdin().read_exact(&mut release).is_err() || release != [1] {
        return Err("benchmark release");
    }
    Ok(())
}

fn dispatch() -> Result<(), &'static str> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [cmd] if cmd == "verify" => local::verify(),
        [cmd] if cmd == "sample" => local::verify_with(sample),
        [cmd, arg] if cmd == "run" => {
            let arg = arg.parse().map_err(|_| "expected signed 32-bit argument")?;
            let mut wasm = Vec::new();
            std::io::stdin()
                .lock()
                .take(2049)
                .read_to_end(&mut wasm)
                .map_err(|_| "module input")?;
            println!("{}", local::run(&wasm, arg)?);
            Ok(())
        }
        _ => Err("expected verify, sample or run ARG"),
    }
}

fn main() -> ExitCode {
    if !engine::is_hypervisor_present() {
        eprintln!("Flash refused unavailable Apple hypervisor");
        return ExitCode::from(3);
    }
    match dispatch() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Flash refused {error}");
            ExitCode::FAILURE
        }
    }
}
