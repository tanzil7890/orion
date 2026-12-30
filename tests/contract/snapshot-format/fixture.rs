//! Synthetic metadata only. These 60-byte blobs exercise framing and have no
//! corresponding customer, secret or decryptable checkpoint.
use orion_artifacts::{Descriptor, Digest, MediaType};
use orion_domain::{Fence, Generation, Scope};
use orion_snapshot::{Artifact, Capture, Encryption, FlashProfile, Manifest, VolumeBarrier};
use ring::signature::Ed25519KeyPair;

pub fn key() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[17; 32]).unwrap()
}

pub fn capture() -> Capture {
    let sandbox_id = "sbx_018f7465-04d4-7000-8000-000000000003".parse().unwrap();
    Capture {
        scope: Scope {
            org: "org_018f7465-04d4-7000-8000-000000000001".parse().unwrap(),
            project: "prj_018f7465-04d4-7000-8000-000000000002".parse().unwrap(),
        },
        snapshot_id: "snp_018f7465-04d4-7000-8000-000000000004".parse().unwrap(),
        sandbox_id,
        lineage: sandbox_id,
        generation: Generation::FIRST,
        fence: Fence::FIRST,
        template_digest: Digest::of(b"template"),
        policy_digest: Digest::of(b"policy"),
        eligibility_digest: Digest::of(b"broker eligibility evidence"),
        cpu_compatibility_domain: Digest::of(b"test CPU domain"),
    }
}

pub fn manifest() -> Manifest {
    let artifact = |byte, media| Artifact {
        descriptor: Descriptor::of(&[byte; 60], media).unwrap(),
        nonce: hex::encode([byte; 12]),
    };
    Manifest {
        profile: FlashProfile::v1(),
        capture: capture(),
        created_at_ms: 1_730_000_000_000,
        encryption: Encryption {
            algorithm: "aes256_gcm".into(),
            key_id: "test-wrap-1".into(),
            wrapped_key: hex::encode([3; 60]),
        },
        memory_artifacts: vec![artifact(1, MediaType::Memory)],
        filesystem_artifacts: vec![artifact(2, MediaType::Filesystem)],
        volume_barriers: vec![VolumeBarrier {
            volume_id: "vol_018f7465-04d4-7000-8000-000000000005".parse().unwrap(),
            position: 7,
        }],
    }
}
