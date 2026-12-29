//! Development provider. No raw secret delivery operation on the wire.
#![cfg(target_os = "linux")]
use orion_errors::{Code, Result};
use ring::hmac;
use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::Path,
    time::Instant,
};
use zeroize::Zeroizing;

pub struct Provider {
    material: Option<Zeroizing<Vec<u8>>>,
    expires: Instant,
}
impl Provider {
    pub fn development(bytes: Vec<u8>, expires: Instant) -> Self {
        Self {
            material: Some(Zeroizing::new(bytes)),
            expires,
        }
    }
    pub fn revoke(&mut self) {
        self.material = None;
    }
    fn lookup(&self, reference: &str) -> Result<&[u8]> {
        if reference != "dev/sign" || Instant::now() >= self.expires {
            return Err(Code::Forbidden);
        }
        self.material
            .as_ref()
            .map(|v| v.as_slice())
            .ok_or(Code::Forbidden)
    }
    pub fn sign(&self, reference: &str, message: &str) -> Result<Vec<u8>> {
        if message.len() > 1024 {
            return Err(Code::InvalidArgument);
        }
        let key = hmac::Key::new(hmac::HMAC_SHA256, self.lookup(reference)?);
        Ok(hmac::sign(&key, message.as_bytes()).as_ref().to_vec())
    }
    /// Only the exclusive lineage owner may use this internal delivery boundary.
    /// No public API, credential copies, undo operation or re-enable on revocation.
    pub fn expose(&self, reference: &str, root: &Path, receive: impl FnOnce(&[u8])) -> Result<()> {
        let bytes = self.lookup(reference)?;
        let mut marker = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(root.join("taint"))
            .map_err(|_| Code::Forbidden)?;
        marker
            .write_all(b"SecretExposed\nSnapshotBlocked\n")
            .and_then(|()| marker.sync_all())
            .and_then(|()| File::open(root)?.sync_all())
            .map_err(|_| Code::Unavailable)?;
        receive(bytes);
        Ok(())
    }
}
pub fn allow_copy(root: &Path) -> Result<()> {
    if !root.is_dir()
        || !matches!(std::fs::symlink_metadata(root.join("taint")),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
    {
        return Err(Code::Forbidden);
    }
    Ok(())
}
#[cfg(test)]
#[path = "../../../tests/security/secrets/provider.rs"]
mod tests;
