use crate::{Capture, VerifiedManifest, fixture::*};
use orion_artifacts::{Descriptor, Digest, MediaType};
use orion_domain::{OrganizationId, ProjectId, SandboxId, SnapshotId};
use orion_errors::Code;
use ring::signature::{Ed25519KeyPair, KeyPair};

const GOLDEN: &[u8] = include_bytes!("v1.json");

#[test]
fn exact_golden_bytes_and_descriptor_order() {
    let signed = manifest().sign(&key()).unwrap();
    assert_eq!(signed, GOLDEN);
    let verified =
        VerifiedManifest::verify(GOLDEN, key().public_key().as_ref(), &capture()).unwrap();
    assert_eq!(verified.manifest(), &manifest());
    assert_eq!(verified.scope(), capture().scope);
    assert_eq!(
        verified.descriptor(),
        Descriptor::of(GOLDEN, MediaType::Manifest).unwrap()
    );
    assert_eq!(
        verified.descriptors().copied().collect::<Vec<_>>(),
        [
            Descriptor::of(&[1; 60], MediaType::Memory).unwrap(),
            Descriptor::of(&[2; 60], MediaType::Filesystem).unwrap(),
        ]
    );
}

#[test]
fn independently_pinned_key_and_capture() {
    let wrong = Ed25519KeyPair::from_seed_unchecked(&[18; 32]).unwrap();
    assert_eq!(
        VerifiedManifest::verify(GOLDEN, wrong.public_key().as_ref(), &capture()).unwrap_err(),
        Code::Forbidden
    );
    let changes: [fn(&mut Capture); 11] = [
        |c| c.scope.org = OrganizationId::generate(),
        |c| c.scope.project = ProjectId::generate(),
        |c| c.snapshot_id = SnapshotId::generate(),
        |c| c.sandbox_id = SandboxId::generate(),
        |c| c.lineage = SandboxId::generate(),
        |c| c.generation = c.generation.next().unwrap(),
        |c| c.fence = c.fence.next().unwrap(),
        |c| c.template_digest = Digest::of(b"old template"),
        |c| c.policy_digest = Digest::of(b"revoked"),
        |c| c.eligibility_digest = Digest::of(b"blocked"),
        |c| c.cpu_compatibility_domain = Digest::of(b"other CPU"),
    ];
    for change in changes {
        let mut expected = capture();
        change(&mut expected);
        assert_eq!(
            VerifiedManifest::verify(GOLDEN, key().public_key().as_ref(), &expected).unwrap_err(),
            Code::Forbidden
        );
    }
}
