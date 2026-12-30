use crate::{Cas, exclusive, io};
use orion_artifacts::{Descriptor, Digest, verify_stored};
use orion_errors::{Code, Result};
use std::{
    fs::File,
    io::{Read, Seek},
    time::SystemTime,
};
use uuid::Uuid;

/// The same descriptor that passed verification holds the shared kernel
/// lock. No path, writable handle or early unlock is available to consumers.
pub struct Pin(File);

impl Read for Pin {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}

impl Cas {
    // Called with the partition locked. A malformed request for a valid
    // digest must never cause another reader's good bytes to be quarantined.
    fn checked(&self, digest: Digest) -> Result<(Pin, u64)> {
        let name = digest.to_string();
        let mut file = self.file(&name)?;
        file.try_lock_shared().map_err(io)?;
        let len = file.metadata().map_err(io)?.len();
        match verify_stored(digest, len, &mut file) {
            Ok(()) => {
                file.rewind().map_err(io)?;
                Ok((Pin(file), len))
            }
            Err(Code::IncompatibleTemplate) => {
                file.unlock().map_err(io)?;
                if exclusive(&file)? {
                    self.rename(&name, &format!(".bad-{digest}-{}", Uuid::new_v4().simple()))?;
                }
                Err(Code::IncompatibleTemplate)
            }
            Err(code) => Err(code),
        }
    }

    pub(super) fn pin(&self, descriptor: &Descriptor) -> Result<Pin> {
        let (pin, len) = self.checked(descriptor.digest())?;
        if len != descriptor.size() {
            return Err(Code::IncompatibleTemplate);
        }
        pin.0.set_modified(SystemTime::now()).map_err(io)?;
        Ok(pin)
    }

    /// Check all published objects, isolating corruption. Inventory also
    /// reclaims abandoned staging files, but never a live writer's file.
    pub fn scrub(&self) -> Result<crate::Usage> {
        let _guard = self.transaction()?;
        for entry in self.inventory()?.live {
            match self.checked(entry.digest) {
                Ok(_) | Err(Code::IncompatibleTemplate) => {}
                Err(code) => return Err(code),
            }
        }
        Ok(self.inventory()?.usage)
    }
}
