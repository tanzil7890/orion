//! Shared local acceptance sequence. Compiled into both native test hosts.
use engine::{Sandbox, SandboxBuilder};
use std::{fs::File, io::Read, time::Instant};

type Result<T> = std::result::Result<T, &'static str>;
const ADD: &[u8] = &[
    0, 97, 115, 109, 1, 0, 0, 0, 1, 7, 1, 96, 2, 127, 127, 1, 127, 3, 2, 1, 0, 7, 7, 1, 3, 114,
    117, 110, 0, 0, 10, 9, 1, 7, 0, 32, 0, 32, 1, 106, 11,
];

fn create() -> Result<Sandbox> {
    let image = include_bytes!(env!("ORION_GUEST"));
    let builder = SandboxBuilder::from_bytes(image.to_vec());
    if builder.shared_mem_size().map_err(|_| "memory layout")? > 64 * 1024 * 1024 {
        return Err("guest memory limit");
    }
    builder
        .host_print(|_: String| Ok(0_i32))
        .build()
        .map_err(|_| "guest boot")
}

fn initialize(vm: &mut Sandbox, method: &'static str) -> Result<()> {
    let mut data = vec![0; 16];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut data))
        .map_err(|_| "entropy")?;
    if data[..8] == [0; 8] || vm.call::<i32>(method, data).ok() != Some(0) {
        return Err("guest initialization");
    }
    Ok(())
}

fn invoke(vm: &mut Sandbox, packet: Vec<u8>) -> Result<Vec<u8>> {
    vm.call::<Vec<u8>>("OrionInvoke", packet)
        .map_err(|_| "guest call")
}

fn number(frame: &[u8]) -> Result<Option<i32>> {
    match frame {
        [1, 0, len @ 1..=11, 0, data @ ..] if data.len() == usize::from(*len) => {
            let n = std::str::from_utf8(data)
                .ok()
                .and_then(|s| s.parse::<i32>().ok())
                .filter(|n| n.to_string().as_bytes() == data)
                .ok_or("invalid guest integer")?;
            Ok(Some(n))
        }
        [1, 1, 0, 15, err @ ..] if err == b"module rejected" => Ok(None),
        _ => Err("invalid guest response"),
    }
}

fn counter(vm: &mut Sandbox, op: u8, expected: i32) -> Result<()> {
    if number(&invoke(vm, vec![1, op, 0])?)? != Some(expected) {
        return Err("counter mismatch");
    }
    Ok(())
}

fn identity(vm: &mut Sandbox) -> Result<Vec<u8>> {
    match invoke(vm, vec![1, 6, 0])?.as_slice() {
        [1, 0, 32, 0, id @ ..] if id.len() == 32 && id.iter().all(u8::is_ascii_hexdigit) => {
            Ok(id.to_vec())
        }
        _ => Err("invalid guest identity"),
    }
}

fn packet(wasm: &[u8], arg: i32) -> Result<Vec<u8>> {
    if !(8..=2048).contains(&wasm.len()) {
        return Err("module length");
    }
    let mut request = vec![2];
    request.extend_from_slice(&arg.to_le_bytes());
    request.extend_from_slice(wasm);
    Ok(request)
}

pub fn run(wasm: &[u8], arg: i32) -> Result<i32> {
    let request = packet(wasm, arg)?;
    let mut vm = create()?;
    initialize(&mut vm, "OrionSeed")?;
    number(&invoke(&mut vm, request)?)?.ok_or("module rejected")
}

/// Exercise the same guest ABI on each architecture. Timings are observations
/// from this process only. No state or identity crosses the process boundary.
pub fn verify() -> Result<()> {
    verify_with(|_, _| Ok(()))
}

/// The optional observer receives only timings, while the guest is still live.
pub fn verify_with(before_drop: impl FnOnce([u128; 7], &[u128; 100]) -> Result<()>) -> Result<()> {
    let start = Instant::now();
    let mut vm = create()?;
    let create_ns = start.elapsed().as_nanos();
    let seed = Instant::now();
    initialize(&mut vm, "OrionSeed")?;
    let seed_ns = seed.elapsed().as_nanos();
    let boot_us = start.elapsed().as_micros();
    let start = Instant::now();
    counter(&mut vm, 2, 0)?;
    let first_ns = start.elapsed().as_nanos();
    counter(&mut vm, 3, 1)?;
    let first = identity(&mut vm)?;
    let start = Instant::now();
    let checkpoint = vm.snapshot().map_err(|_| "snapshot")?;
    let snapshot_ns = start.elapsed().as_nanos();
    let snapshot_us = snapshot_ns / 1000;
    counter(&mut vm, 3, 2)?;
    let start = Instant::now();
    vm.restore(checkpoint).map_err(|_| "restore")?;
    let restore_ns = start.elapsed().as_nanos();
    let refresh = Instant::now();
    initialize(&mut vm, "OrionRefresh")?;
    let refresh_ns = refresh.elapsed().as_nanos();
    let restore_us = start.elapsed().as_micros();
    counter(&mut vm, 2, 1)?;
    let next = identity(&mut vm)?;
    if first[..16] == next[..16] || first[16..] == next[16..] {
        return Err("repeated identity after restore");
    }
    let req = packet(ADD, 41)?;
    let start = Instant::now();
    let result = invoke(&mut vm, req)?;
    let wasm_ns = start.elapsed().as_nanos();
    if number(&result)? != Some(42) {
        return Err("first Wasm sum");
    }
    let mut spin = ADD[..30].to_vec();
    spin.extend_from_slice(&[10, 11, 1, 9, 0, 3, 64, 12, 0, 11, 65, 0, 11]);
    for bad in [&[0; 8][..], &spin] {
        if number(&invoke(&mut vm, packet(bad, 0)?)?)?.is_some() {
            return Err("invalid or unbounded module accepted");
        }
    }
    // The same validated module returns 42 for zero and loops for nonzero.
    // A malformed fixture cannot accidentally satisfy the fuel test.
    spin.truncate(30);
    spin.extend_from_slice(&[10, 13, 1, 11, 0, 3, 64, 32, 0, 13, 0, 11, 65, 42, 11]);
    if number(&invoke(&mut vm, packet(&spin, 0)?)?)? != Some(42)
        || number(&invoke(&mut vm, packet(&spin, 1)?)?)?.is_some()
    {
        return Err("conditional loop fuel check");
    }
    let mut samples = [0u128; 100];
    for ns in &mut samples {
        let req = packet(ADD, 41)?;
        let start = Instant::now();
        let result = invoke(&mut vm, req)?;
        *ns = start.elapsed().as_nanos();
        if number(&result)? != Some(42) {
            return Err("Wasm sum");
        }
    }
    counter(&mut vm, 2, 1)?;
    before_drop(
        [
            create_ns,
            seed_ns,
            first_ns,
            snapshot_ns,
            restore_ns,
            refresh_ns,
            wasm_ns,
        ],
        &samples,
    )?;
    drop(vm);
    #[cfg(target_os = "linux")]
    if run(ADD, -41)? != -41 {
        return Err("fresh VM result");
    }
    samples.sort_unstable();
    println!(
        "PASS Flash boot, counter rewind, identity refresh, module rejection, fuel and Wasm=42"
    );
    println!(
        "boot_seed_us={boot_us} snapshot_us={snapshot_us} restore_refresh_us={restore_us} wasm_n=100 wasm_p50_ns={} wasm_p95_ns={}",
        samples[49], samples[94]
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    // Parsing the real embedded image and constructing its page layout is
    // possible even on a builder without permission to create a vCPU.
    #[test]
    fn native_loader_accepts_the_embedded_guest() {
        let image = include_bytes!(env!("ORION_GUEST"));
        let layout = SandboxBuilder::from_bytes(image.to_vec())
            .shared_mem_size()
            .unwrap();
        assert!((1..=64 * 1024 * 1024).contains(&layout));
        assert!(
            SandboxBuilder::from_bytes(vec![0; 64])
                .shared_mem_size()
                .is_err()
        );
    }

    #[test]
    fn replies_are_exact_and_bounded() {
        assert_eq!(number(&[1, 0, 2, 0, 52, 50]), Ok(Some(42)));
        assert_eq!(number(b"\x01\x01\x00\x0fmodule rejected"), Ok(None));
        for invalid in [
            &[][..],
            &[1, 0, 0, 0],
            &[1, 0, 2, 0, 48, 49],
            &[1, 0, 1, 0, 49, 50],
            &[2, 0, 1, 0, 49],
            &[1, 1, 0, 0],
            &[1, 0, 1, 1, 49],
            &[1, 0, 1, 0, 255],
        ] {
            assert!(number(invalid).is_err());
        }
    }
    #[test]
    fn module_boundaries_and_signed_argument() {
        for n in [0, 7, 2049] {
            assert!(packet(&vec![0; n], 0).is_err());
        }
        assert_eq!(packet(&[0; 2048], 0).unwrap().len(), 2053);
        assert_eq!(&packet(ADD, -2).unwrap()[..5], &[2, 254, 255, 255, 255]);
    }
}
