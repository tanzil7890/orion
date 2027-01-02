//! Build only in the pinned external qualification workspace.
#![forbid(unsafe_code)]
mod benchmark;
mod checks;
mod image;
mod local;
mod runtime;
mod warm;
mod worker;
use engine::{Sandbox, SandboxBuilder};
use orion_runtime_flash::{Failure, MAX_ECHO, check_platform, request, verify_response};
use std::process::ExitCode;

fn build(builder: SandboxBuilder) -> engine::Result<Sandbox> {
    // No guest printing to logs or application-defined capabilities.
    builder.host_print(|_: String| Ok(0_i32)).build()
}
fn call(guest: &mut Sandbox, input: Vec<u8>) -> Result<Vec<u8>, Failure> {
    guest
        .call::<Vec<u8>>("OrionEcho", input)
        .map_err(|_| Failure::Call)
}
fn echo(guest: &mut Sandbox, step: u32, payload: &[u8]) -> Result<(), Failure> {
    let input = request(payload)?;
    let response = call(guest, input.clone())?;
    verify_response(&input, step, &response)
}
fn qualify() -> Result<(), Failure> {
    check_platform(env!("ORION_SDK_VERSION"))?;
    if !engine::is_hypervisor_present() {
        return Err(Failure::Device);
    }
    if std::env::args().nth(1).as_deref() == Some("runner") {
        return worker::run().map_err(|e| {
            eprintln!("Worker stopped {:?} errno {:?}", e.kind(), e.raw_os_error());
            Failure::Call
        });
    }
    if std::env::args().nth(1).as_deref() == Some("benchmark") {
        return benchmark::run().map_err(|_| Failure::Call);
    }
    if let Some(mode @ ("warm" | "admitted")) = std::env::args().nth(1).as_deref() {
        return warm::run(mode).map_err(|code| {
            eprintln!("Template qualification refused {code:?}");
            Failure::Snapshot
        });
    }
    let bytes = include_bytes!(env!("ORION_GUEST"));
    let mut first = build(SandboxBuilder::from_bytes(bytes.to_vec())).map_err(|_| Failure::Boot)?;
    let template = first.snapshot().map_err(|_| Failure::Snapshot)?;
    for malformed in [vec![], vec![2, 1, 1], vec![1, 2, 1], vec![1; MAX_ECHO + 3]] {
        if !call(&mut first, malformed)?.is_empty() {
            return Err(Failure::InvalidOutput);
        }
    }
    echo(&mut first, 1, b"Hello Orion")?;
    echo(&mut first, 2, &[0xf1; MAX_ECHO])?;
    println!("PASS Flash KVM guest executed two stateful calls and rejected malformed input");
    let mut second =
        build(SandboxBuilder::from_snapshot(template.clone())).map_err(|_| Failure::Clone)?;
    echo(&mut second, 1, b"second instance")?;
    echo(&mut first, 3, b"first instance")?;
    first.restore(template).map_err(|_| Failure::Restore)?;
    echo(&mut first, 1, b"reset")?;
    echo(&mut second, 2, b"untouched")?;
    println!("PASS independent counters and explicit rewind");
    drop(first);
    drop(second);
    local::verify().map_err(|error| {
        eprintln!("Local qualification failed {error}");
        Failure::Call
    })?;
    checks::run().map_err(|code| {
        eprintln!("Contract failed {code:?}");
        Failure::Call
    })?;
    Ok(())
}
fn main() -> ExitCode {
    match qualify() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Flash probe refused {e:?}");
            ExitCode::from(if e == Failure::Device { 3 } else { 1 })
        }
    }
}
