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
