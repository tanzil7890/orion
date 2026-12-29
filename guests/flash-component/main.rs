#![no_std]
#![no_main]
#![forbid(unsafe_code)]
extern crate alloc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};
use sdk::{error::Result, guest_function};

static SEQUENCE: AtomicU32 = AtomicU32::new(0);

#[guest_function("OrionEcho")]
fn echo(input: Vec<u8>) -> Result<Vec<u8>> {
    if !(3..=130).contains(&input.len())
        || input[0] != 1
        || input.len() != usize::from(input[1]) + 2
    {
        return Ok(Vec::new());
    }
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    let mut output = Vec::with_capacity(4 + input.len());
    output.extend_from_slice(&sequence.to_le_bytes());
    output.extend_from_slice(&input);
    Ok(output)
}

// Template pages start empty. These identifiers are test values, never keys.
// A fresh OS nonce and a separate random sample are supplied on each restore.
use core::sync::atomic::AtomicU64;
static NONCE: AtomicU64 = AtomicU64::new(0);
static SAMPLE: AtomicU64 = AtomicU64::new(0);
static COUNT: AtomicU32 = AtomicU32::new(0);

#[guest_function("OrionSeed")]
fn seed(input: Vec<u8>) -> Result<i32> {
    if input.len() != 16 || NONCE.load(Ordering::Relaxed) != 0 || COUNT.load(Ordering::Relaxed) != 0
    {
        return Ok(-1);
    }
    NONCE.store(
        u64::from_le_bytes(input[..8].try_into().unwrap()),
        Ordering::Relaxed,
    );
    SAMPLE.store(
        u64::from_le_bytes(input[8..].try_into().unwrap()),
        Ordering::Relaxed,
    );
    Ok(0)
}

fn result(code: u8, out: &[u8], err: &[u8]) -> Vec<u8> {
    let mut data = alloc::vec![1, code, out.len() as u8, err.len() as u8];
    data.extend_from_slice(out);
    data.extend_from_slice(err);
    data
}

#[guest_function("OrionInvoke")]
fn invoke(packet: Vec<u8>) -> Result<Vec<u8>> {
    if packet.first() == Some(&2) && NONCE.load(Ordering::Relaxed) != 0 {
        return Ok(match run_module(&packet) {
            Some(n) => result(0, alloc::format!("{n}").as_bytes(), b""),
            None => result(1, b"", b"module rejected"),
        });
    }
    if NONCE.load(Ordering::Relaxed) == 0
        || !(3..=131).contains(&packet.len())
        || packet[0] != 1
        || packet[2] as usize != packet.len() - 3
    {
        return Ok(Vec::new());
    }
    let input = &packet[3..];
    if packet[1] != 1 && !input.is_empty() {
        return Ok(Vec::new());
    }
    let response = match packet[1] {
        1 if !input.is_empty() => result(0, input, b""),
        2 => result(
            0,
            alloc::format!("{}", COUNT.load(Ordering::Relaxed)).as_bytes(),
            b"",
        ),
        3 => result(
            0,
            alloc::format!("{}", COUNT.fetch_add(1, Ordering::Relaxed) + 1).as_bytes(),
            b"",
        ),
        4 => result(0, b"first\nsecond\n", b""),
        5 => result(1, b"", b"component failed\n"),
        6 => result(
            0,
            alloc::format!(
                "{:016x}{:016x}",
                NONCE.load(Ordering::Relaxed),
                SAMPLE.load(Ordering::Relaxed)
            )
            .as_bytes(),
            b"",
        ),
        7 => panic!("guest trap fixture"),
        8 => loop {
            core::hint::spin_loop();
        },
        9 => result(0, &[b'x'; 200], &[b'y'; 200]),
        _ => Vec::new(),
    };
    Ok(response)
}

// The bytecode parser and interpreter both live inside the disposable VM.
// Each request gets a fresh store. No WASI, imports, or system handles.
fn run_module(packet: &[u8]) -> Option<i32> {
    use wasmi::{Config, Engine, Linker, Module, Store, StoreLimitsBuilder};
    if !(13..=2053).contains(&packet.len()) {
        return None;
    }
    let arg = i32::from_le_bytes(packet[1..5].try_into().ok()?);
    let mut cfg = Config::default();
    cfg.consume_fuel(true)
        .set_max_recursion_depth(32)
        .set_min_stack_height(1024)
        .set_max_stack_height(16384);
    let engine = Engine::new(&cfg);
    let module = Module::new(&engine, &packet[5..]).ok()?;
    if module.imports().len() != 0 {
        return None;
    }
    let limits = StoreLimitsBuilder::new()
        .instances(1)
        .memories(1)
        .memory_size(65536)
        .tables(1)
        .table_elements(64)
        .build();
    let mut store = Store::new(&engine, limits);
    store.limiter(|s| s);
    store.set_fuel(50000).ok()?;
    let instance = Linker::new(&engine)
        .instantiate_and_start(&mut store, &module)
        .ok()?;
    instance
        .get_typed_func::<(i32, i32), i32>(&store, "run")
        .ok()?
        .call(&mut store, (arg, COUNT.load(Ordering::Relaxed) as i32))
        .ok()
}

#[guest_function("OrionRefresh")]
fn refresh(data: Vec<u8>) -> Result<i32> {
    if data.len() != 16 || NONCE.load(Ordering::Relaxed) == 0 {
        return Ok(-1);
    }
    NONCE.store(
        u64::from_le_bytes(data[..8].try_into().unwrap()),
        Ordering::Relaxed,
    );
    SAMPLE.store(
        u64::from_le_bytes(data[8..].try_into().unwrap()),
        Ordering::Relaxed,
    );
    Ok(0)
}
