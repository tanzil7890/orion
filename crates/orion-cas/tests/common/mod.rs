use orion_artifacts::{Descriptor, MediaType};
use orion_cas::Limits;
use orion_domain::Scope;
use std::{fs::Permissions, io::Read, os::unix::fs::PermissionsExt};

pub(super) const A: &[u8; 64] = &[1; 64];
pub(super) const B: &[u8; 64] = &[2; 64];
pub(super) const ONE: Limits = Limits {
    max_bytes: 64,
    max_objects: 1,
    reserve_bytes: 0,
};

pub(super) fn root() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

pub(super) fn tenant() -> Scope {
    Scope {
        org: "org_018f7465-04d4-7000-8000-000000000001".parse().unwrap(),
        project: "prj_018f7465-04d4-7000-8000-000000000002".parse().unwrap(),
    }
}

pub(super) fn descriptor(data: &[u8]) -> Descriptor {
    Descriptor::of(data, MediaType::Memory).unwrap()
}

pub(super) fn check(mut pin: impl Read, expected: &[u8]) {
    let mut bytes = Vec::new();
    pin.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, expected);
}
