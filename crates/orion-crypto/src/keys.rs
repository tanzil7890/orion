use crate::DataKey;
use orion_errors::Result;

/// V1 key management boundary. Providers must authenticate the caller's
/// associated data, enforce key release policy and reject unknown key IDs.
/// Wrapped bytes contain a 12-byte nonce, 32-byte ciphertext and 16-byte tag.
pub trait KeyProvider: Send + Sync {
    fn key_id(&self) -> &str;
    fn wrap(&self, key: &DataKey, aad: &[u8]) -> Result<[u8; 60]>;
    fn unwrap(&self, key_id: &str, wrapped: &[u8], aad: &[u8]) -> Result<DataKey>;
}

#[cfg(any(test, feature = "development"))]
pub use development::DevelopmentKeys;

#[cfg(any(test, feature = "development"))]
mod development {
    use super::*;
    use orion_errors::Code;
    use ring::{hkdf, signature::Ed25519KeyPair};
    use zeroize::Zeroizing;

    /// Local, opt-in provider. The caller supplies and scrubs the host root.
    pub struct DevelopmentKeys {
        wrapping: DataKey,
        signer: Ed25519KeyPair,
    }

    impl DevelopmentKeys {
        pub fn new(root: &[u8]) -> Result<Self> {
            if root.len() != 32 || root == [0; 32] {
                return Err(Code::InvalidArgument);
            }
            let salt = hkdf::Salt::new(hkdf::HKDF_SHA256, b"orion.checkpoint.keys.v1");
            let prk = salt.extract(root);
            let derive = |purpose: &[u8]| -> Result<Zeroizing<[u8; 32]>> {
                let mut bytes = Zeroizing::new([0; 32]);
                prk.expand(&[purpose], hkdf::HKDF_SHA256)
                    .map_err(|_| Code::Internal)?
                    .fill(&mut bytes[..])
                    .map_err(|_| Code::Internal)?;
                Ok(bytes)
            };
            let wrapping = DataKey::from_provider(derive(b"wrap")?)?;
            let signer = Ed25519KeyPair::from_seed_unchecked(&derive(b"sign")?[..])
                .map_err(|_| Code::Internal)?;
            Ok(Self { wrapping, signer })
        }

        pub fn signer(&self) -> &Ed25519KeyPair {
            &self.signer
        }
    }

    impl KeyProvider for DevelopmentKeys {
        fn key_id(&self) -> &str {
            "dev-v1"
        }

        fn wrap(&self, key: &DataKey, aad: &[u8]) -> Result<[u8; 60]> {
            key.wrap_with(|bytes| {
                self.wrapping
                    .seal(bytes.to_vec(), aad)?
                    .try_into()
                    .map_err(|_| Code::Internal)
            })
        }

        fn unwrap(&self, key_id: &str, wrapped: &[u8], aad: &[u8]) -> Result<DataKey> {
            if key_id != self.key_id() || wrapped.len() != 60 {
                return Err(Code::IncompatibleTemplate);
            }
            let bytes = self.wrapping.open(wrapped.to_vec(), aad)?;
            let mut secret = Zeroizing::new([0; 32]);
            secret.copy_from_slice(&bytes);
            DataKey::from_provider(secret)
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{DataKey, DevelopmentKeys, KeyProvider};
    use ring::signature::{ED25519, KeyPair, UnparsedPublicKey};

    #[test]
    fn refuse_missing_or_malformed_root() {
        for root in [&[][..], &[0; 32], &[1; 31], &[1; 33]] {
            assert!(DevelopmentKeys::new(root).is_err());
        }
    }

    #[test]
    fn rewrap_without_reencrypting_the_payload() {
        let keys = DevelopmentKeys::new(&[7; 32]).unwrap();
        let provider: &dyn KeyProvider = &keys;
        let key = DataKey::generate().unwrap();
        let ciphertext = key.seal(vec![42], b"chunk").unwrap();
        let wrapped = provider.wrap(&key, b"capture").unwrap();
        assert_ne!(
            &wrapped[..12],
            &provider.wrap(&key, b"capture").unwrap()[..12]
        );
        drop(key);

        let reopened = DevelopmentKeys::new(&[7; 32]).unwrap();
        let signature = keys.signer().sign(b"manifest");
        UnparsedPublicKey::new(&ED25519, reopened.signer().public_key())
            .verify(b"manifest", signature.as_ref())
            .unwrap();
        let restored = reopened
            .unwrap(provider.key_id(), &wrapped, b"capture")
            .unwrap();
        let rotated = DevelopmentKeys::new(&[8; 32]).unwrap();
        assert_ne!(
            keys.signer().public_key().as_ref(),
            rotated.signer().public_key().as_ref()
        );
        let updated = rotated.wrap(&restored, b"capture").unwrap();
        assert!(
            reopened
                .unwrap(provider.key_id(), &updated, b"capture")
                .is_err()
        );
        let recovered = rotated
            .unwrap(rotated.key_id(), &updated, b"capture")
            .unwrap();
        assert_eq!(
            recovered.open(ciphertext, b"chunk").unwrap().as_slice(),
            &[42]
        );
    }

    #[test]
    fn wrong_context_key_and_invalid_envelope_cannot_release_key_material() {
        let keys = DevelopmentKeys::new(&[7; 32]).unwrap();
        let key = DataKey::generate().unwrap();
        let id = keys.key_id();
        let wrapped = keys.wrap(&key, b"tenant-1").unwrap();
        assert!(keys.wrap(&key, b"").is_err());
        assert!(keys.unwrap(id, &wrapped, b"tenant-2").is_err());
        assert!(keys.unwrap("other", &wrapped, b"tenant-1").is_err());
        assert!(keys.unwrap(id, &[1; 61], b"tenant-1").is_err());
        for n in 0..wrapped.len() {
            assert!(keys.unwrap(id, &wrapped[..n], b"tenant-1").is_err());
            let mut damaged = wrapped;
            damaged[n] ^= 1;
            assert!(keys.unwrap(id, &damaged, b"tenant-1").is_err());
        }
    }
}
