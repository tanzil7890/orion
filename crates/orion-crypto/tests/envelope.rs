use orion_artifacts::{Descriptor, MAX_BLOB, MAX_MANIFEST, MediaType};
use orion_crypto::DataKey;
use zeroize::Zeroizing;

#[test]
fn bytes_follow_the_manifest_framing_and_authenticate_each_chunk() {
    let key = DataKey::generate().unwrap();
    let other = DataKey::generate().unwrap();
    let plaintext = b"synthetic checkpoint".to_vec();
    let sealed = key.seal(plaintext.clone(), b"scope/chunk").unwrap();
    let descriptor = Descriptor::of(&sealed, MediaType::Memory).unwrap();
    assert_eq!(descriptor.payload_size(), plaintext.len() as u64);
    let another = key.seal(plaintext.clone(), b"scope/chunk").unwrap();
    assert_ne!(&sealed[..12], &another[..12]);
    assert!(other.open(sealed.clone(), b"scope/chunk").is_err());
    assert!(key.open(sealed.clone(), b"other/chunk").is_err());
    for n in 0..sealed.len() {
        assert!(key.open(sealed[..n].to_vec(), b"scope/chunk").is_err());
        let mut damaged = sealed.clone();
        damaged[n] ^= 1;
        assert!(key.open(damaged, b"scope/chunk").is_err());
    }
    let result: Zeroizing<Vec<u8>> = key.open(sealed, b"scope/chunk").unwrap();
    assert_eq!(*result, plaintext);
}

#[test]
fn reject_empty_and_oversized_inputs() {
    assert!(DataKey::from_provider(Zeroizing::new([0; 32])).is_err());
    let key = DataKey::generate().unwrap();
    assert!(key.seal(vec![], b"context").is_err());
    assert!(key.seal(vec![1], b"").is_err());
    assert!(
        key.seal(vec![1], &vec![1; MAX_MANIFEST as usize + 1])
            .is_err()
    );
    assert!(
        key.seal(vec![0; MAX_BLOB as usize - 27], b"context")
            .is_err()
    );
    assert!(
        key.open(vec![0; MAX_BLOB as usize + 1], b"context")
            .is_err()
    );
}
