use orion_artifacts::{MAX_BLOB, MAX_MANIFEST};
use orion_errors::{Code, Result};
use ring::{
    aead::{self, Aad, LessSafeKey, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
use zeroize::Zeroizing;

const PREFIX: usize = 12;
const OVERHEAD: usize = PREFIX + 16;

/// A fresh AES-256 key for one checkpoint. Never print or serialize its bytes.
pub struct DataKey(Zeroizing<[u8; 32]>);

impl DataKey {
    pub fn generate() -> Result<Self> {
        let mut bytes = Zeroizing::new([0; 32]);
        SystemRandom::new()
            .fill(&mut bytes[..])
            .map_err(|_| Code::Unavailable)?;
        Self::from_provider(bytes)
    }

    /// Provider boundary for authenticated key release. The provider owns
    /// authorization and verification of the wrapping context.
    pub fn from_provider(bytes: Zeroizing<[u8; 32]>) -> Result<Self> {
        if *bytes == [0; 32] {
            return Err(Code::InvalidArgument);
        }
        Ok(Self(bytes))
    }

    /// Borrow key material only for a trusted provider's wrapping operation.
    /// The provider must scrub any copies and return only the wrapped key.
    pub fn wrap_with(&self, wrap: impl FnOnce(&[u8; 32]) -> Result<[u8; 60]>) -> Result<[u8; 60]> {
        wrap(&self.0)
    }

    fn cipher(&self, aad: &[u8]) -> Result<LessSafeKey> {
        if aad.is_empty() || aad.len() as u64 > MAX_MANIFEST {
            return Err(Code::InvalidArgument);
        }
        UnboundKey::new(&aead::AES_256_GCM, &self.0[..])
            .map(LessSafeKey::new)
            .map_err(|_| Code::Internal)
    }

    /// Encode nonce || ciphertext || tag. Never reallocate a buffer while
    /// it contains plaintext. On failure the entire owned buffer is scrubbed.
    pub fn seal(&self, plaintext: Vec<u8>, aad: &[u8]) -> Result<Vec<u8>> {
        let mut body = Zeroizing::new(plaintext);
        if body.is_empty() || body.len() > MAX_BLOB as usize - OVERHEAD {
            return Err(Code::InvalidArgument);
        }
        let mut nonce = [0; PREFIX];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| Code::Unavailable)?;
        let tag = self
            .cipher(aad)?
            .seal_in_place_separate_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(aad),
                &mut body,
            )
            .map_err(|_| Code::Internal)?;
        let mut sealed = std::mem::take(&mut *body);
        let size = sealed.len();
        sealed
            .try_reserve_exact(OVERHEAD)
            .map_err(|_| Code::ResourceExhausted)?;
        sealed.resize(size + PREFIX, 0);
        sealed.copy_within(..size, PREFIX);
        sealed[..PREFIX].copy_from_slice(&nonce);
        sealed.extend_from_slice(tag.as_ref());
        Ok(sealed)
    }

    /// Authenticate the complete envelope before exposing any plaintext.
    pub fn open(&self, sealed: Vec<u8>, aad: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        let mut body = Zeroizing::new(sealed);
        if body.len() <= OVERHEAD || body.len() as u64 > MAX_BLOB {
            return Err(Code::IncompatibleTemplate);
        }
        let nonce = Nonce::try_assume_unique_for_key(&body[..PREFIX])
            .map_err(|_| Code::IncompatibleTemplate)?;
        let len = self
            .cipher(aad)?
            .open_within(nonce, Aad::from(aad), &mut body, PREFIX..)
            .map_err(|_| Code::IncompatibleTemplate)?
            .len();
        body.truncate(len);
        Ok(body)
    }
}
