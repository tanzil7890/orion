//! Development node admission for the closed Flash template profile.
//! The controller holds a committed activation pin across this operation.
//! Neither a directory name nor the envelope selects a trust key or tenant.
use orion_artifacts::{Descriptor, Digest, Store, copy_verified};
use orion_domain::Scope;
use orion_errors::{Code, Result};

pub struct Approval {
    pub scope: Scope,
    pub revision: Digest,
    pub public_key: [u8; 32],
}

pub struct Bundle<'a> {
    pub envelope: &'a [u8],
    pub guest: &'a [u8],
    pub warm: &'a [u8],
    pub reports: [&'a [u8]; 4],
}

/// Keep both CAS pins while the approved template crosses the worker pipe.
pub struct Admitted<P> {
    _component: P,
    _snapshot: P,
    bytes: Vec<u8>,
}
impl<P> Admitted<P> {
    pub fn snapshot(&self) -> &[u8] {
        &self.bytes
    }
}

fn retain<S: Store>(cache: &S, descriptor: &Descriptor, mut source: &[u8]) -> Result<S::Reader> {
    // A corrupted delivery must fail even on a cache hit.
    if source.len() as u64 != descriptor.size() || Digest::of(source) != descriptor.digest() {
        return Err(Code::IncompatibleTemplate);
    }
    match cache.get(descriptor) {
        Err(Code::NotFound) => cache.put(descriptor, &mut source),
        result => result,
    }
}

pub fn admit<S: Store>(
    cache: &S,
    pin: &Approval,
    bundle: Bundle<'_>,
) -> Result<Admitted<S::Reader>> {
    if pin.scope != cache.scope() {
        return Err(Code::Forbidden);
    }
    let verified = orion_image::verify(bundle.envelope, &pin.public_key, pin.scope)?;
    if pin.revision != verified.revision() {
        return Err(Code::PreconditionFailed);
    }
    let manifest = verified.manifest();
    let e = &manifest.evidence;
    for (bytes, expected) in
        bundle
            .reports
            .into_iter()
            .zip([e.sbom, e.provenance, e.vulnerabilities, e.compatibility])
    {
        if !(1..=512 * 1024).contains(&bytes.len()) || Digest::of(bytes) != expected {
            return Err(Code::IncompatibleTemplate);
        }
    }
    let mut component = retain(cache, &manifest.image.component, bundle.guest)?;
    copy_verified(
        &manifest.image.component,
        &mut component,
        &mut std::io::sink(),
    )?;
    let mut snapshot = retain(cache, &manifest.snapshot, bundle.warm)?;
    let mut bytes = Vec::with_capacity(manifest.snapshot.size() as usize);
    copy_verified(&manifest.snapshot, &mut snapshot, &mut bytes)?;
    Ok(Admitted {
        _component: component,
        _snapshot: snapshot,
        bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use orion_artifacts::MediaType;
    use orion_cas::{Cas, Limits};
    use orion_domain::{OrganizationId, ProjectId};
    use std::{fs, io::Read, os::unix::fs::PermissionsExt};

    #[test]
    fn a_cache_hit_cannot_authorize_changed_bytes() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let cache = Cas::open(
            dir.path(),
            Scope {
                org: OrganizationId::generate(),
                project: ProjectId::generate(),
            },
            Limits {
                max_objects: 1,
                max_bytes: 1024,
                reserve_bytes: 0,
            },
        )
        .unwrap();
        let desc = Descriptor::of(b"first", MediaType::WarmTemplate).unwrap();
        let first = retain(&cache, &desc, b"first").unwrap();
        let mut hit = retain(&cache, &desc, b"first").unwrap();
        let mut data = Vec::new();
        hit.read_to_end(&mut data).unwrap();
        assert_eq!(data, b"first");
        assert!(matches!(
            retain(&cache, &desc, b"other"),
            Err(Code::IncompatibleTemplate)
        ));
        let next = Descriptor::of(b"other", MediaType::WarmTemplate).unwrap();
        assert!(matches!(
            retain(&cache, &next, b"other"),
            Err(Code::ResourceExhausted)
        ));
        drop((first, hit));
        retain(&cache, &next, b"other").unwrap();
    }
}
