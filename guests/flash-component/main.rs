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
