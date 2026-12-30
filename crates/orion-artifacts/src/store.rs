use crate::{Descriptor, Digest, MAX_BLOB};
use orion_domain::Scope;
use orion_errors::{Code, Result};
use sha2::{Digest as _, Sha256};
use std::io::{self, Read, Write};

/// Trusted callers select the tenant partition before any I/O. Successful
/// calls return a fresh reader at offset zero and pin the object until drop.
/// Unverified or partially received bytes must never be published.
pub trait Store: Send + Sync {
    type Reader: Read + Send;
    fn scope(&self) -> Scope;
    fn put(&self, descriptor: &Descriptor, source: &mut dyn Read) -> Result<Self::Reader>;
    fn get(&self, descriptor: &Descriptor) -> Result<Self::Reader>;
}

/// The sink must be private staging. Reject trailing bytes after reading at
/// most one past the declared length, even from a non-seekable source.
pub fn copy_verified(
    descriptor: &Descriptor,
    source: &mut dyn Read,
    sink: &mut dyn Write,
) -> Result<()> {
    transfer(descriptor.digest(), descriptor.size(), source, sink)
}

/// Scrub a local object independently of any caller-supplied media metadata.
pub fn verify_stored(digest: Digest, size: u64, source: &mut dyn Read) -> Result<()> {
    if !(1..=MAX_BLOB).contains(&size) {
        return Err(Code::IncompatibleTemplate);
    }
    transfer(digest, size, source, &mut io::sink())
}

fn transfer(digest: Digest, size: u64, source: &mut dyn Read, sink: &mut dyn Write) -> Result<()> {
    let mut hash = Sha256::new();
    let mut remaining = size;
    let mut buffer = [0; 32 * 1024];
    loop {
        let cap = (remaining + 1).min(buffer.len() as u64) as usize;
        let n = match source.read(&mut buffer[..cap]) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(Code::Unavailable),
            Ok(0) => break,
            Ok(n) if n > cap || n as u64 > remaining => return Err(Code::IncompatibleTemplate),
            Ok(n) => n,
        };
        hash.update(&buffer[..n]);
        sink.write_all(&buffer[..n])
            .map_err(|_| Code::Unavailable)?;
        remaining -= n as u64;
    }
    if remaining != 0 || &<[u8; 32]>::from(hash.finalize()) != digest.as_bytes() {
        return Err(Code::IncompatibleTemplate);
    }
    Ok(())
}
