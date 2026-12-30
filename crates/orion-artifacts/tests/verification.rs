use orion_artifacts::{Descriptor, Digest, MAX_BLOB, MAX_MANIFEST, MediaType, copy_verified};
use orion_errors::Code;
use std::io::{self, Read};

#[test]
fn one_canonical_digest_representation() {
    let digest = Digest::of(b"abc");
    assert_eq!(
        digest.to_string(),
        "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(digest.to_string().parse(), Ok(digest));
    for bad in [
        "sha256:".to_owned(),
        digest.to_string().to_uppercase(),
        format!("sha256:{}", "A".repeat(64)),
        format!("sha256:{}", "/".repeat(64)),
        format!("{digest}0"),
        format!("../{digest}"),
    ] {
        assert!(bad.parse::<Digest>().is_err());
    }
}

#[test]
fn deserialization_enforces_the_same_policy_as_construction() {
    use MediaType::*;
    let digest = Digest::of(b"payload");
    for (kind, min, max) in [
        (Memory, 29, MAX_BLOB),
        (Filesystem, 29, MAX_BLOB),
        (Manifest, 1, MAX_MANIFEST),
    ] {
        for size in [min - 1, min, max, max + 1, u64::MAX] {
            let d = Descriptor::new(digest, size, kind);
            assert_eq!(d.is_ok(), (min..=max).contains(&size));
            let mut value =
                serde_json::to_value(Descriptor::new(digest, min, kind).unwrap()).unwrap();
            value["size"] = size.into();
            assert_eq!(serde_json::from_value::<Descriptor>(value).ok(), d.ok());
        }
    }
    let valid = Descriptor::new(digest, 64, Memory).unwrap();
    for (name, bad) in [
        ("compression", "other"),
        ("encryption", "none"),
        ("media_type", "manifest"),
        ("extra", "x"),
    ] {
        let mut v = serde_json::to_value(valid).unwrap();
        v[name] = bad.into();
        assert!(serde_json::from_value::<Descriptor>(v).is_err());
    }
}

#[test]
fn short_reads_and_bounded_overflow_detection() {
    let bytes = vec![7; 100_000];
    let descriptor = Descriptor::of(&bytes, MediaType::Memory).unwrap();
    let mut output = Vec::new();
    let mut input = bytes[..3].chain(&bytes[3..]);
    copy_verified(&descriptor, &mut input, &mut output).unwrap();
    assert_eq!(output, bytes);
    let mut excess = io::repeat(7).take(1_000_000);
    assert_eq!(
        copy_verified(&descriptor, &mut excess, &mut io::sink()),
        Err(Code::IncompatibleTemplate)
    );
    assert_eq!(excess.limit(), 899_999);
    for mut invalid in [&bytes[..99_999], &[6; 100_000][..]] {
        assert_eq!(
            copy_verified(&descriptor, &mut invalid, &mut io::sink()),
            Err(Code::IncompatibleTemplate)
        );
    }
}
