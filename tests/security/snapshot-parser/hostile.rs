use crate::{Artifact, Manifest, VerifiedManifest, fixture::*};
use orion_artifacts::{Descriptor, Digest, MAX_BLOB, MAX_MANIFEST, MediaType};
use orion_errors::{Code, Result};
use ring::signature::KeyPair;

const GOLDEN: &str = include_str!("../../contract/snapshot-format/v1.json");

fn verify(bytes: &[u8]) -> Result<VerifiedManifest> {
    VerifiedManifest::verify(bytes, key().public_key().as_ref(), &capture())
}

#[test]
fn reject_truncation_excess_input_and_malformed_json() {
    let pair = key();
    for end in 0..GOLDEN.len() {
        assert!(
            VerifiedManifest::verify(
                &GOLDEN.as_bytes()[..end],
                pair.public_key().as_ref(),
                &capture()
            )
            .is_err()
        );
    }
    assert_eq!(
        verify(&vec![b' '; MAX_MANIFEST as usize + 1]).unwrap_err(),
        Code::PayloadTooLarge
    );
    assert!(verify(&[0xff; 32]).is_err());
    assert!(verify(&[b'['; 4096]).is_err());
    for (from, to) in [
        (r#""manifest":"#, r#""other":1,"manifest":"#),
        (r#""generation":1"#, r#""generation":1,"generation":1"#),
        (r#""generation":1"#, r#""generation":0"#),
        (r#""size":60"#, r#""size":18446744073709551616"#),
        (r#""size":60"#, r#""size":28"#),
        (r#""compression":"none""#, r#""compression":"zip""#),
        (r#""encryption":"aes256_gcm""#, r#""encryption":"none""#),
        ("snp_", "sbx_"),
        ("eligibility_digest", "evidence"),
        ("sha256:", "sha1:"),
        ("flash", r#"fl\u0061sh"#),
        ("{", "{ "),
    ] {
        let changed = GOLDEN.replacen(from, to, 1);
        assert_ne!(changed, GOLDEN);
        assert_eq!(
            verify(changed.as_bytes()).unwrap_err(),
            Code::InvalidArgument
        );
    }
    assert!(verify(format!("{GOLDEN}\n").as_bytes()).is_err());
}

#[test]
fn altered_content_and_wrong_signature_domain() {
    let tampered = GOLDEN.replace(r#""position":7"#, r#""position":8"#);
    assert_eq!(verify(tampered.as_bytes()).unwrap_err(), Code::Forbidden);
    let payload = serde_json::to_string(&manifest()).unwrap();
    let sig = hex::encode(key().sign(payload.as_bytes()).as_ref());
    let wrong = format!(r#"{{"manifest":{payload},"signature":"{sig}"}}"#);
    assert_eq!(verify(wrong.as_bytes()).unwrap_err(), Code::Forbidden);
}

#[test]
fn bound_chunk_count_independently_of_byte_count() {
    let mut m = manifest();
    m.filesystem_artifacts.clear();
    m.volume_barriers.clear();
    for byte in 4..=131u8 {
        m.memory_artifacts.push(Artifact {
            descriptor: Descriptor::of(&[byte; 29], MediaType::Memory).unwrap(),
            nonce: hex::encode([byte; 12]),
        });
    }
    assert_eq!(m.sign(&key()).unwrap_err(), Code::InvalidArgument);
    m.memory_artifacts.pop();
    let checked = verify(&m.sign(&key()).unwrap()).unwrap();
    assert_eq!(checked.descriptors().count(), 128);
}

#[test]
fn signing_and_verification_reject_invalid_metadata() {
    let cases: &[fn(&mut Manifest)] = &[
        |m| m.profile.snapshot_format_version += 1,
        |m| m.profile.snapshot_type = "template".into(),
        |m| m.profile.runtime_backend = "development".into(),
        |m| m.profile.runtime_backend_version = "0.21.0".into(),
        |m| m.profile.guest_abi_version = 1,
        |m| m.profile.host_os = "macos".into(),
        |m| m.profile.architecture = "aarch64".into(),
        |m| m.profile.secret_exposure = "exposed".into(),
        |m| m.profile.creator.clear(),
        |m| m.profile.network_resume_policy = "keep".into(),
        |m| m.capture.eligibility_digest = Digest::of(b""),
        |m| m.created_at_ms = 0,
        |m| m.encryption.algorithm = "none".into(),
        |m| m.encryption.key_id = "../key".into(),
        |m| m.encryption.wrapped_key.clear(),
        |m| m.memory_artifacts.clear(),
        |m| m.memory_artifacts[0].nonce = "A".repeat(24),
        |m| m.filesystem_artifacts[0].nonce = m.memory_artifacts[0].nonce.clone(),
        |m| {
            m.filesystem_artifacts[0].descriptor =
                Descriptor::of(&[1; 60], MediaType::Filesystem).unwrap()
        },
        |m| {
            m.memory_artifacts[0].descriptor =
                Descriptor::of(b"manifest", MediaType::Manifest).unwrap()
        },
        |m| {
            m.memory_artifacts[0].descriptor =
                Descriptor::new(Digest::of(b"large"), MAX_BLOB, MediaType::Memory).unwrap()
        },
        |m| m.volume_barriers[0].position = 0,
        |m| m.volume_barriers.push(m.volume_barriers[0].clone()),
    ];
    for change in cases {
        let mut m = manifest();
        change(&mut m);
        let rejection = m.sign(&key()).unwrap_err();
        // Sign independently so invalid metadata reaches the reader with
        // a valid signature and the matching capture.
        let payload = serde_json::to_string(&m).unwrap();
        let message = format!("orion.checkpoint.manifest.v1\0{payload}");
        let sig = hex::encode(key().sign(message.as_bytes()).as_ref());
        let forged = format!(r#"{{"manifest":{payload},"signature":"{sig}"}}"#);
        assert_eq!(
            VerifiedManifest::verify(forged.as_bytes(), key().public_key().as_ref(), &m.capture)
                .unwrap_err(),
            rejection
        );
    }
}

#[test]
fn bound_plaintext_image_across_chunks_and_total_stored_bytes() {
    let max = crate::manifest::FLASH_IMAGE_LIMIT;
    #[cfg(target_os = "linux")]
    assert_eq!(max, orion_protocol::flash::MAX_IMAGE as u64);
    let mut m = manifest();
    let descriptor = |n| Descriptor::new(Digest::of(b"second"), n, MediaType::Memory).unwrap();
    let last = max - m.memory_artifacts[0].descriptor.payload_size() + 28;
    m.memory_artifacts.push(Artifact {
        descriptor: descriptor(last),
        nonce: hex::encode([4; 12]),
    });
    verify(&m.sign(&key()).unwrap()).unwrap();
    m.memory_artifacts[1].descriptor = descriptor(last + 1);
    assert_eq!(m.sign(&key()).unwrap_err(), Code::PayloadTooLarge);
    m.memory_artifacts[1].descriptor = descriptor(last);
    let space = MAX_BLOB - max - 56;
    let filesystem = |n| Descriptor::new(Digest::of(b"files"), n, MediaType::Filesystem).unwrap();
    m.filesystem_artifacts[0].descriptor = filesystem(space);
    verify(&m.sign(&key()).unwrap()).unwrap();
    m.filesystem_artifacts[0].descriptor = filesystem(space + 1);
    assert_eq!(m.sign(&key()).unwrap_err(), Code::PayloadTooLarge);
}

#[test]
fn reject_single_byte_mutations_throughout_the_golden_envelope() {
    let pair = key();
    let public = pair.public_key().as_ref();
    let expected = capture();
    let mut changed = GOLDEN.as_bytes().to_vec();
    for i in 0..changed.len() {
        changed[i] ^= 1;
        assert!(VerifiedManifest::verify(&changed, public, &expected).is_err());
        changed[i] ^= 1;
    }
}
