use orion_artifacts::{Descriptor, Digest, MAX_BLOB, MAX_MANIFEST, MediaType};
use orion_domain::{Fence, Generation, SandboxId, Scope, SnapshotId, VolumeId};
use orion_errors::{Code, Result};
use ring::signature::{ED25519, Ed25519KeyPair, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

// The Linux transport and broker enforce this limit on the complete
// serialized VM image. Splitting the image must not increase that budget.
pub(crate) const FLASH_IMAGE_LIMIT: u64 = 48 * 1024 * 1024;

const DOMAIN: &[u8] = b"orion.checkpoint.manifest.v1\0";

/// Supply these bindings from trusted state, independently of the envelope.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capture {
    pub scope: Scope,
    pub snapshot_id: SnapshotId,
    pub sandbox_id: SandboxId,
    pub lineage: SandboxId,
    pub generation: Generation,
    pub fence: Fence,
    pub template_digest: Digest,
    pub policy_digest: Digest,
    pub eligibility_digest: Digest,
    pub cpu_compatibility_domain: Digest,
}

/// Every field is fixed for v1. A new backend or exposure class needs a
/// separately reviewed profile, even if it uses the same artifact encoding.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlashProfile {
    pub snapshot_format_version: u32,
    pub snapshot_type: String,
    pub runtime_backend: String,
    pub runtime_backend_version: String,
    pub guest_abi_version: u32,
    pub host_os: String,
    pub architecture: String,
    pub network_resume_policy: String,
    pub secret_exposure: String,
    pub creator: String,
}

impl FlashProfile {
    pub fn v1() -> Self {
        Self {
            snapshot_format_version: 1,
            snapshot_type: "sandbox_checkpoint".into(),
            runtime_backend: "flash".into(),
            runtime_backend_version: "0.20.0".into(),
            guest_abi_version: 2,
            host_os: "linux".into(),
            architecture: "x86_64".into(),
            network_resume_policy: "invalidate".into(),
            secret_exposure: "unexposed".into(),
            creator: "orion-broker".into(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub descriptor: Descriptor,
    /// Lowercase hex of the 12-byte nonce prefixed to the encrypted blob.
    pub nonce: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Encryption {
    pub algorithm: String,
    pub key_id: String,
    /// Lowercase hex of the wrapping nonce, encrypted data key and tag.
    pub wrapped_key: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeBarrier {
    pub volume_id: VolumeId,
    pub position: u64,
}

/// Untrusted until verified. Artifact order defines chunk order. Barrier
/// order is by volume ID. Struct field order is part of the v1 encoding.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub profile: FlashProfile,
    pub capture: Capture,
    pub created_at_ms: u64,
    pub encryption: Encryption,
    pub memory_artifacts: Vec<Artifact>,
    pub filesystem_artifacts: Vec<Artifact>,
    pub volume_barriers: Vec<VolumeBarrier>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    manifest: Manifest,
    signature: String,
}

fn canonical(value: &impl Serialize) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|_| Code::InvalidArgument)
}

fn lower_hex(value: &str, bytes: usize) -> bool {
    value.len() == 2 * bytes
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl Manifest {
    fn validate(&self) -> Result<()> {
        if self.profile != FlashProfile::v1() {
            return Err(Code::IncompatibleTemplate);
        }
        let capture = &self.capture;
        let enc = &self.encryption;
        if self.created_at_ms == 0
            || [
                capture.template_digest,
                capture.policy_digest,
                capture.eligibility_digest,
                capture.cpu_compatibility_domain,
            ]
            .iter()
            .any(|d| d.as_bytes() == &[0; 32] || *d == Digest::of(b""))
            || enc.algorithm != "aes256_gcm"
            || !(1..=64).contains(&enc.key_id.len())
            || !enc
                .key_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            || !lower_hex(&enc.wrapped_key, 12 + 32 + 16)
            || self.volume_barriers.len() > 16
            || self.volume_barriers.iter().any(|v| v.position == 0)
            || self
                .volume_barriers
                .windows(2)
                .any(|w| w[0].volume_id >= w[1].volume_id)
            || self.memory_artifacts.is_empty()
            || self.memory_artifacts.len() + self.filesystem_artifacts.len() > 128
        {
            return Err(Code::InvalidArgument);
        }
        let mut digests = BTreeSet::new();
        let mut nonces = BTreeSet::new();
        let mut bytes = 0;
        for (parts, media) in [
            (&self.memory_artifacts, MediaType::Memory),
            (&self.filesystem_artifacts, MediaType::Filesystem),
        ] {
            for part in parts {
                let descriptor = part.descriptor;
                if descriptor.media_type() != media
                    || !digests.insert(descriptor.digest())
                    || !lower_hex(&part.nonce, 12)
                    || !nonces.insert(&part.nonce)
                {
                    return Err(Code::InvalidArgument);
                }
                bytes += descriptor.size();
            }
        }
        let image_bytes: u64 = self
            .memory_artifacts
            .iter()
            .map(|part| part.descriptor.payload_size())
            .sum();
        if bytes > MAX_BLOB || image_bytes > FLASH_IMAGE_LIMIT {
            return Err(Code::PayloadTooLarge);
        }
        Ok(())
    }

    fn signing_bytes(&self) -> Result<Vec<u8>> {
        Ok([DOMAIN, &canonical(self)?].concat())
    }

    /// Authenticate metadata only. The caller owns key selection, eligibility
    /// evidence and encryption of the referenced artifacts.
    pub fn sign(&self, key: &Ed25519KeyPair) -> Result<Vec<u8>> {
        self.validate()?;
        let signature = hex::encode(key.sign(&self.signing_bytes()?).as_ref());
        let bytes = canonical(&Envelope {
            manifest: self.clone(),
            signature,
        })?;
        if bytes.len() as u64 > MAX_MANIFEST {
            return Err(Code::PayloadTooLarge);
        }
        Ok(bytes)
    }
}

/// Only the signed metadata and expected capture have been verified.
/// Blob integrity and decryption must be checked separately before use.
#[derive(Debug)]
pub struct VerifiedManifest {
    manifest: Manifest,
    descriptor: Descriptor,
}

impl VerifiedManifest {
    pub fn verify(bytes: &[u8], public_key: &[u8], expected: &Capture) -> Result<Self> {
        if bytes.len() as u64 > MAX_MANIFEST {
            return Err(Code::PayloadTooLarge);
        }
        let envelope: Envelope =
            serde_json::from_slice(bytes).map_err(|_| Code::InvalidArgument)?;
        if !lower_hex(&envelope.signature, 64) || canonical(&envelope)? != bytes {
            return Err(Code::InvalidArgument);
        }
        let manifest = envelope.manifest;
        manifest.validate()?;
        let signature = hex::decode(envelope.signature).map_err(|_| Code::InvalidArgument)?;
        UnparsedPublicKey::new(&ED25519, public_key)
            .verify(&manifest.signing_bytes()?, &signature)
            .map_err(|_| Code::Forbidden)?;
        if manifest.capture != *expected {
            return Err(Code::Forbidden);
        }
        Ok(Self {
            manifest,
            descriptor: Descriptor::of(bytes, MediaType::Manifest)?,
        })
    }

    pub fn scope(&self) -> Scope {
        self.manifest.capture.scope
    }
    pub fn descriptor(&self) -> Descriptor {
        self.descriptor
    }
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }
    pub fn artifacts(&self) -> impl Iterator<Item = &Artifact> {
        self.manifest
            .memory_artifacts
            .iter()
            .chain(&self.manifest.filesystem_artifacts)
    }
    pub fn descriptors(&self) -> impl Iterator<Item = &Descriptor> {
        self.artifacts().map(|a| &a.descriptor)
    }
}
