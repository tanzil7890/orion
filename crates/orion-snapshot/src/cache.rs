use crate::{Artifact, Capture, VerifiedManifest};
use orion_artifacts::{Descriptor, MediaType, Store, copy_verified};
use orion_errors::{Code, Result};
use std::io::{Chain, Cursor, ErrorKind, Read};

type Chunk<R> = Chain<Cursor<[u8; 12]>, R>;

/// All pins live until this handle drops, including after the final read.
/// The chunks are still encrypted. No key release or restore is authorized.
pub struct PinnedSnapshot<R> {
    verified: VerifiedManifest,
    _manifest_pin: R,
    chunks: Vec<Chunk<R>>,
}

impl<R: Read> PinnedSnapshot<R> {
    pub fn verified(&self) -> &VerifiedManifest {
        &self.verified
    }

    /// Borrow the complete stored bytes, including each nonce, in signed
    /// memory then filesystem order. Readers retain their current position.
    pub fn readers(&mut self) -> impl Iterator<Item = (&Artifact, &mut dyn Read)> {
        self.verified
            .artifacts()
            .zip(self.chunks.iter_mut().map(|r| r as &mut dyn Read))
    }
}

fn check_nonce<R: Read>(artifact: &Artifact, mut reader: R) -> Result<Chunk<R>> {
    let mut prefix = [0; 12];
    reader
        .read_exact(&mut prefix)
        .map_err(|error| match error.kind() {
            ErrorKind::UnexpectedEof => Code::IncompatibleTemplate,
            _ => Code::Unavailable,
        })?;
    if hex::encode(prefix) != artifact.nonce {
        return Err(Code::IncompatibleTemplate);
    }
    Ok(Cursor::new(prefix).chain(reader))
}

/// Authenticate the exact expected manifest before requesting any chunk.
/// Both stores must enforce their partition and verify descriptors on get
/// and put. Only an explicit local miss permits a fetch.
pub fn cache_verified<O: Store, L: Store>(
    origin: &O,
    local: &L,
    expected: &Descriptor,
    public_key: &[u8],
    capture: &Capture,
) -> Result<PinnedSnapshot<L::Reader>> {
    if origin.scope() != capture.scope || local.scope() != capture.scope {
        return Err(Code::Forbidden);
    }
    if expected.media_type() != MediaType::Manifest {
        return Err(Code::InvalidArgument);
    }

    let mut bytes = Vec::with_capacity(expected.size() as usize);
    let cached = match local.get(expected) {
        Ok(mut pin) => {
            copy_verified(expected, &mut pin, &mut bytes)?;
            Some(pin)
        }
        Err(Code::NotFound) => {
            copy_verified(expected, &mut origin.get(expected)?, &mut bytes)?;
            None
        }
        Err(error) => return Err(error),
    };
    let verified = VerifiedManifest::verify(&bytes, public_key, capture)?;
    let mut chunks = Vec::new();
    for artifact in verified.artifacts() {
        let descriptor = &artifact.descriptor;
        let pin = match local.get(descriptor) {
            Ok(pin) => pin,
            Err(Code::NotFound) => {
                let mut input = check_nonce(artifact, origin.get(descriptor)?)?;
                local.put(descriptor, &mut input)?
            }
            Err(error) => return Err(error),
        };
        chunks.push(check_nonce(artifact, pin)?);
    }

    // A failed cold fill can leave unreferenced chunks for eviction. Never
    // publish a new manifest before acquiring every local chunk pin.
    let manifest_pin = match cached {
        Some(pin) => pin,
        None => local.put(expected, &mut bytes.as_slice())?,
    };
    Ok(PinnedSnapshot {
        verified,
        _manifest_pin: manifest_pin,
        chunks,
    })
}
