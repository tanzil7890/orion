use crate::verify;
use orion_artifacts::{Descriptor, Digest, MediaType};
use orion_domain::Scope;
use orion_errors::{Code, Result};
use orion_image::{Evidence, MAX_GUEST, MAX_WARM, Manifest};
use rustix::fs::{self, Mode, OFlags as F};
use serde_json::Value;
use std::{fs::File, io::Read, os::unix::fs::MetadataExt, path::Path};

/// All inputs are fixed children of a supervisor-provisioned staging root.
pub fn read(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let stat = path.symlink_metadata().map_err(|_| Code::NotFound)?;
    if !stat.is_file() || stat.nlink() != 1 || !(1..=limit).contains(&stat.len()) {
        return Err(Code::InvalidArgument);
    }
    let file = File::from(
        fs::open(
            path,
            F::RDONLY | F::CLOEXEC | F::NOFOLLOW | F::NONBLOCK,
            Mode::empty(),
        )
        .map_err(|_| Code::Forbidden)?,
    );
    let m = file.metadata().map_err(|_| Code::Unavailable)?;
    if (m.dev(), m.ino()) != (stat.dev(), stat.ino()) {
        return Err(Code::Forbidden);
    }
    let mut bytes = Vec::with_capacity(stat.len() as usize);
    file.take(stat.len() + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Code::Unavailable)?;
    if bytes.len() as u64 != stat.len() {
        return Err(Code::Forbidden);
    }
    Ok(bytes)
}

fn report(root: &Path, name: &str) -> Result<(Digest, Value)> {
    let bytes = read(&root.join(name), 512 * 1024)?;
    let doc: Value = serde_json::from_slice(&bytes).map_err(|_| Code::InvalidArgument)?;
    // Ambiguous JSON, repeated fields and alternate encodings fail closed.
    if !doc.is_object() || serde_json::to_vec(&doc).map_err(|_| Code::Internal)? != bytes {
        return Err(Code::InvalidArgument);
    }
    Ok((Digest::of(&bytes), doc))
}

pub fn assemble(
    root: &Path,
    scope: Scope,
    name: &str,
    sequence: u64,
    commit: &str,
    host: Digest,
) -> Result<Manifest> {
    let guest = read(&root.join("guest.elf"), MAX_GUEST)?;
    if !guest.starts_with(b"\x7fELF") || Digest::of(&guest) != orion_image::guest_pin()? {
        return Err(Code::IncompatibleTemplate);
    }
    let warm = read(&root.join("warm.snapshot"), MAX_WARM)?;
    let (sbom, inventory) = report(root, "sbom.json")?;
    let (vulnerabilities, audit) = report(root, "vulnerabilities.json")?;
    let (compatibility, checks) = report(root, "compatibility.json")?;
    let (provenance, origin) = report(root, "provenance.json")?;
    let manifest = Manifest::new(
        scope,
        name,
        sequence,
        guest.len() as u64,
        Descriptor::of(&warm, MediaType::WarmTemplate)?,
        Evidence {
            sbom,
            provenance,
            vulnerabilities,
            compatibility,
        },
    )?;
    verify::evidence(
        &manifest, commit, host, &inventory, &audit, &checks, &origin,
    )?;
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuse_wrong_type_symlink_and_oversize() {
        let root = tempfile::tempdir().unwrap();
        let p = root.path().join("test");
        std::fs::write(&p, b"1234").unwrap();
        assert!(read(&p, 3).is_err());
        assert_eq!(read(&p, 4).unwrap(), b"1234");
        assert!(read(root.path(), 4).is_err());
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&p, &link).unwrap();
        assert!(read(&link, 4).is_err());
        std::fs::write(p, b"{\"a\":1,\"a\":2}").unwrap();
        assert!(report(root.path(), "test").is_err());
    }
}
