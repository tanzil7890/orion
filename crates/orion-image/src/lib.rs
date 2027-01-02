//! Immutable development templates. No loader, registry client or execution in the verifier.
#[cfg(all(
    any(feature = "dev-builder", feature = "dev-issuer"),
    not(debug_assertions)
))]
compile_error!("Image qualification is unavailable in production builds");

#[cfg(feature = "dev-builder")]
pub mod oci;

mod manifest;
pub use manifest::*;
use orion_artifacts::Digest;
use orion_domain::Scope;
use orion_errors::{Code, Result};
use ring::signature::{self, UnparsedPublicKey};
use serde::{Deserialize, Serialize};

const DOMAIN: &[u8] = b"orion.private.flash.template.v1\0";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    manifest: Manifest,
    signature: String,
}

fn encode(value: &impl Serialize) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(value).map_err(|_| Code::InvalidArgument)?;
    if bytes.len() > MAX_ENVELOPE {
        return Err(Code::PayloadTooLarge);
    }
    Ok(bytes)
}

fn message(manifest: &Manifest) -> Result<Vec<u8>> {
    manifest.validate()?;
    Ok([DOMAIN, encode(manifest)?.as_slice()].concat())
}

/// The development publisher runs outside the build and inspection workers.
#[cfg(feature = "dev-issuer")]
pub fn sign(manifest: Manifest, issuer: &signature::Ed25519KeyPair) -> Result<Vec<u8>> {
    let signature = hex::encode(issuer.sign(&message(&manifest)?).as_ref());
    encode(&Envelope {
        manifest,
        signature,
    })
}

/// Authentication of metadata alone does not establish publication, the
/// validity of a live pin, or the integrity of any supplied artifact.
#[derive(Debug)]
pub struct Verified {
    manifest: Manifest,
    revision: Digest,
}

pub fn verify(bytes: &[u8], public_key: &[u8; 32], expected: Scope) -> Result<Verified> {
    if bytes.len() > MAX_ENVELOPE {
        return Err(Code::PayloadTooLarge);
    }
    let envelope: Envelope = serde_json::from_slice(bytes).map_err(|_| Code::InvalidArgument)?;
    if encode(&envelope)? != bytes
        || envelope.signature.len() != 128
        || envelope.signature.bytes().any(|c| c.is_ascii_uppercase())
    {
        return Err(Code::InvalidArgument);
    }
    let signature = hex::decode(envelope.signature).map_err(|_| Code::InvalidArgument)?;
    let manifest = envelope.manifest;
    if manifest.scope != expected {
        return Err(Code::Forbidden);
    }
    let input = message(&manifest)?;
    UnparsedPublicKey::new(&signature::ED25519, public_key)
        .verify(&input, &signature)
        .map_err(|_| Code::Forbidden)?;
    Ok(Verified {
        revision: Digest::of(&input[DOMAIN.len()..]),
        manifest,
    })
}

impl Verified {
    pub fn image(&self) -> Digest {
        self.manifest.image.component.digest()
    }
    pub fn snapshot(&self) -> Digest {
        self.manifest.snapshot.digest()
    }
    pub fn revision(&self) -> Digest {
        self.revision
    }
    pub fn name(&self) -> &str {
        &self.manifest.name
    }
    pub fn sequence(&self) -> u64 {
        self.manifest.sequence
    }
    pub fn scope(&self) -> Scope {
        self.manifest.scope
    }
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }
}

#[cfg(feature = "test-fixtures")]
pub fn fixture(scope: Scope, name: &str, sequence: u64) -> ([u8; 32], Vec<u8>) {
    use orion_artifacts::{Descriptor, MediaType};
    use signature::KeyPair;
    // Public, reproducible test data. Never load this key from service code.
    let seed = Digest::of(b"Orion catalog contract fixture only");
    let issuer = signature::Ed25519KeyPair::from_seed_unchecked(seed.as_bytes()).unwrap();
    let evidence = Evidence {
        sbom: Digest::of(b"inventory"),
        provenance: Digest::of(b"build"),
        vulnerabilities: Digest::of(b"audit"),
        compatibility: Digest::of(b"compatibility"),
    };
    let snapshot = Descriptor::of(b"test-only", MediaType::WarmTemplate).unwrap();
    let manifest = Manifest::new(scope, name, sequence, 1234, snapshot, evidence).unwrap();
    (
        issuer.public_key().as_ref().try_into().unwrap(),
        sign(manifest, &issuer).unwrap(),
    )
}
