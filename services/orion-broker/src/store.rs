//! Checkpoints are authenticated for one future generation on this host.
use orion_errors::{Code, Result};
use orion_protocol::{
    Lease,
    flash::{Hello, MAX_IMAGE},
};
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use std::{
    fs::{self, File},
    io::Write,
    path::Path,
};

fn io<T>(_: T) -> Code {
    Code::Unavailable
}
fn bad<T>(_: T) -> Code {
    Code::IncompatibleTemplate
}
fn binding(to: Lease, digest: &str) -> Result<Vec<u8>> {
    serde_json::to_vec(&("orion.snapshot.v1", Hello::current(), to, digest)).map_err(bad)
}
pub struct Vault(aead::LessSafeKey);
impl Vault {
    pub fn new(bytes: &[u8]) -> Result<Self> {
        Ok(Self(aead::LessSafeKey::new(
            aead::UnboundKey::new(&aead::AES_256_GCM, bytes).map_err(bad)?,
        )))
    }
    pub fn save(&self, dir: &Path, mut from: Lease, digest: &str, mut data: Vec<u8>) -> Result<()> {
        orion_secret_broker::allow_copy(dir)?;
        if !(1..=MAX_IMAGE).contains(&data.len()) {
            return Err(Code::ResourceExhausted);
        }
        from.generation = from.generation.next()?.next()?;
        let mut nonce = [0; 12];
        SystemRandom::new().fill(&mut nonce).map_err(io)?;
        self.0
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(binding(from, digest)?),
                &mut data,
            )
            .map_err(io)?;
        let mut stage = tempfile::NamedTempFile::new_in(dir).map_err(io)?;
        stage
            .write_all(&nonce)
            .and_then(|()| stage.write_all(&data))
            .and_then(|()| stage.as_file().sync_all())
            .map_err(io)?;
        stage.persist_noclobber(dir.join("state")).map_err(io)?;
        sync(dir)
    }
    pub fn take(&self, dir: &Path, to: Lease, digest: &str) -> Result<Vec<u8>> {
        orion_secret_broker::allow_copy(dir)?;
        let path = dir.join("state");
        let len = fs::metadata(&path).map_err(io)?.len();
        if !(29..=MAX_IMAGE as u64 + 28).contains(&len) {
            return Err(Code::IncompatibleTemplate);
        }
        let mut bytes = fs::read(&path).map_err(io)?;
        if bytes.len() as u64 != len {
            return Err(Code::IncompatibleTemplate);
        }
        let (nonce, body) = bytes.split_at_mut(12);
        let plain = self
            .0
            .open_in_place(
                aead::Nonce::try_assume_unique_for_key(nonce).map_err(bad)?,
                aead::Aad::from(binding(to, digest)?),
                body,
            )
            .map_err(bad)?;
        // Fail closed on uncertain delivery. Never start two owners from the same image.
        fs::remove_file(path).map_err(io)?;
        sync(dir)?;
        Ok(plain.to_vec())
    }
}
pub fn sync(dir: &Path) -> Result<()> {
    File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(|_| Code::OutcomeUnknown)
}
#[cfg(test)]
mod tests {
    use super::*;
    use orion_domain::*;
    #[test]
    fn scope_version_integrity_and_one_use() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        let source = Lease {
            scope: Scope {
                project: ProjectId::generate(),
                org: OrganizationId::generate(),
            },
            sandbox: SandboxId::generate(),
            generation: Generation::FIRST,
            fence: Fence::FIRST,
        };
        let dest = Lease {
            generation: Generation::new(3).unwrap(),
            ..source
        };
        Vault::new(&[7; 32])
            .unwrap()
            .save(dir, source, "digest", b"synthetic-guest-state".to_vec())
            .unwrap();
        let vault = Vault::new(&[7; 32]).unwrap();
        let path = dir.join("state");
        let mut sealed = fs::read(&path).unwrap();
        assert!(!sealed.windows(9).any(|v| v == b"synthetic"));
        assert!(vault.take(dir, source, "digest").is_err());
        assert!(vault.take(dir, dest, "other").is_err());
        assert!(
            vault
                .take(
                    dir,
                    Lease {
                        sandbox: SandboxId::generate(),
                        ..dest
                    },
                    "digest"
                )
                .is_err()
        );
        sealed[12] ^= 1;
        fs::write(&path, &sealed).unwrap();
        assert!(vault.take(dir, dest, "digest").is_err());
        sealed[12] ^= 1;
        fs::write(&path, sealed).unwrap();
        assert_eq!(
            vault.take(dir, dest, "digest").unwrap(),
            b"synthetic-guest-state"
        );
        assert!(vault.take(dir, dest, "digest").is_err());
        fs::write(dir.join("taint"), "").unwrap();
        assert_eq!(
            vault.save(dir, source, "digest", vec![1]),
            Err(Code::Forbidden)
        );
    }
}
