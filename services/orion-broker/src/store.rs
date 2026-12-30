//! Host-local checkpoint identity and read-only compatibility with the
//! original single-envelope vault. All new writes use signed v1 objects.
use orion_artifacts::Digest;
use orion_crypto::DevelopmentKeys;
use orion_errors::{Code, Result};
use orion_protocol::{
    Lease,
    flash::{Hello, MAX_IMAGE},
};
use orion_snapshot::{CheckpointContext, Lineage};
use ring::aead;
use std::{
    fs::{self, File},
    io::Read,
    path::Path,
};
use zeroize::Zeroizing;

fn io<T>(_: T) -> Code {
    Code::Unavailable
}
fn bad<T>(_: T) -> Code {
    Code::IncompatibleTemplate
}

pub fn sync(dir: &Path) -> Result<()> {
    File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(|_| Code::OutcomeUnknown)
}

fn fingerprint() -> Result<Digest> {
    // A control-plane lease only survives on this boot. Include the CPU
    // interface presented to the worker and reject a changed host profile.
    if !cfg!(target_arch = "x86_64") {
        return Err(Code::UnsupportedCapability);
    }
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").map_err(io)?;
    let mut cpu = String::new();
    File::open("/proc/cpuinfo")
        .map_err(io)?
        .take(64 * 1024)
        .read_to_string(&mut cpu)
        .map_err(io)?;
    let flags = cpu
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.trim() == "flags")
        .map(|(_, v)| v.trim())
        .filter(|v| !v.is_empty())
        .ok_or(Code::IncompatibleTemplate)?;
    if boot.trim().len() != 36 {
        return Err(Code::IncompatibleTemplate);
    }
    Ok(Digest::of(
        &serde_json::to_vec(&("linux.x86_64.flash.v1", boot.trim(), flags)).map_err(bad)?,
    ))
}

pub struct Vault {
    pub keys: DevelopmentKeys,
    legacy: aead::LessSafeKey,
    cpu: Digest,
}

impl Vault {
    pub fn new(bytes: &[u8]) -> Result<Self> {
        Ok(Self {
            keys: DevelopmentKeys::new(bytes)?,
            legacy: aead::LessSafeKey::new(
                aead::UnboundKey::new(&aead::AES_256_GCM, bytes).map_err(bad)?,
            ),
            cpu: fingerprint()?,
        })
    }

    pub fn context(&self, dir: &Path, lease: Lease, policy: &str) -> Result<CheckpointContext> {
        orion_secret_broker::allow_copy(dir)?;
        let revoked = match dir.join("revoked").symlink_metadata() {
            Ok(meta) if meta.is_file() && meta.len() == 0 => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            _ => return Err(Code::Forbidden),
        };
        let evidence = serde_json::to_vec(&(
            "orion.unexposed.v1",
            lease.scope,
            lease.sandbox,
            policy,
            revoked,
        ))
        .map_err(bad)?;
        Ok(CheckpointContext {
            scope: lease.scope,
            sandbox_id: lease.sandbox,
            generation: lease.generation,
            fence: lease.fence,
            policy_digest: format!("sha256:{policy}").parse()?,
            template_digest: Digest::of(&serde_json::to_vec(&Hello::current()).map_err(bad)?),
            eligibility_digest: Digest::of(&evidence),
            cpu_compatibility_domain: self.cpu,
        })
    }

    /// Only an original state file without a v1 directory is eligible.
    /// A failed v1 verification can never fall through to this reader.
    pub fn take_legacy(
        &self,
        owner: &mut Lineage,
        to: Lease,
        digest: &str,
        authorize: impl FnOnce() -> Result<()>,
    ) -> Result<Zeroizing<Vec<u8>>> {
        orion_secret_broker::allow_copy(owner.path())?;
        let file = owner.legacy_file()?;
        let len = file.metadata().map_err(io)?.len();
        if !(29..=MAX_IMAGE as u64 + 28).contains(&len) {
            return Err(Code::IncompatibleTemplate);
        }
        let mut bytes = Zeroizing::new(Vec::with_capacity(len as usize));
        file.take(len + 1).read_to_end(&mut bytes).map_err(io)?;
        if bytes.len() as u64 != len {
            return Err(Code::IncompatibleTemplate);
        }
        let nonce = aead::Nonce::try_assume_unique_for_key(&bytes[..12]).map_err(bad)?;
        let aad = serde_json::to_vec(&("orion.snapshot.v1", Hello::current(), to, digest))
            .map_err(bad)?;
        let size = self
            .legacy
            .open_within(nonce, aead::Aad::from(aad), &mut bytes, 12..)
            .map_err(bad)?
            .len();
        bytes.truncate(size);
        authorize()?;
        if !owner.legacy()? {
            return Err(Code::Forbidden);
        }
        fs::remove_file(owner.path().join("state")).map_err(io)?;
        sync(owner.path())?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orion_domain::*;
    #[test]
    fn scope_version_integrity_and_one_use() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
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
        let mut owner = Lineage::open(dir).unwrap();
        let vault = Vault::new(&[7; 32]).unwrap();
        let path = dir.join("state");
        // Deterministic fixture for the original, pre-manifest format.
        let mut payload = b"synthetic-guest-state".to_vec();
        let nonce = [17u8; 12];
        let aad =
            serde_json::to_vec(&("orion.snapshot.v1", Hello::current(), dest, "digest")).unwrap();
        vault
            .legacy
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(aad),
                &mut payload,
            )
            .unwrap();
        fs::write(&path, [&nonce[..], &payload].concat()).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let mut take =
            |lease, policy: &str| vault.take_legacy(&mut owner, lease, policy, || Ok(()));
        let mut sealed = fs::read(&path).unwrap();
        assert!(!sealed.windows(9).any(|v| v == b"synthetic"));
        assert!(take(source, "digest").is_err());
        assert!(take(dest, "other").is_err());
        assert!(
            take(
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
        assert!(take(dest, "digest").is_err());
        sealed[12] ^= 1;
        fs::write(&path, sealed).unwrap();
        assert_eq!(
            take(dest, "digest").unwrap().as_slice(),
            b"synthetic-guest-state"
        );
        assert!(take(dest, "digest").is_err());
        fs::write(dir.join("taint"), "").unwrap();
        assert!(matches!(
            vault.context(dir, source, &"1".repeat(64)),
            Err(Code::Forbidden)
        ));
    }
}
