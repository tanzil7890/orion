use crate::{
    Artifact, Capture, Encryption, FlashProfile, Lineage, Manifest, SafePoint,
    eligibility::check_time, manifest::FLASH_IMAGE_LIMIT,
};
use orion_artifacts::{Descriptor, Digest, MediaType, Store};
use orion_crypto::{DataKey, KeyProvider};
use orion_domain::SnapshotId;
use orion_errors::{Code, Result};
use ring::signature::Ed25519KeyPair;
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Receipt {
    pub snapshot_id: SnapshotId,
    pub manifest: Descriptor,
    pub signature: String,
}

fn encode(value: &impl Serialize) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|_| Code::InvalidArgument)
}

pub(crate) fn reference_aad(capture: &Capture, manifest: &Descriptor) -> Result<Vec<u8>> {
    encode(&("orion.checkpoint.ready.v1", capture, manifest))
}

pub(crate) fn chunk_aad(capture: &Capture, kind: MediaType, size: u64) -> Result<Vec<u8>> {
    encode(&(
        "orion.checkpoint.chunk.v1",
        FlashProfile::v1(),
        capture,
        capture.generation.next()?.next()?,
        kind,
        size,
    ))
}

// The final ciphertext digests exist only after sealing. Authenticate those
// descriptors (including the nonce prefixes) when wrapping the data key.
pub(crate) fn key_aad(manifest: &Manifest) -> Result<Vec<u8>> {
    encode(&(
        "orion.checkpoint.key.v1",
        &manifest.profile,
        &manifest.capture,
        manifest.created_at_ms,
        &manifest.encryption.algorithm,
        &manifest.encryption.key_id,
        &manifest.memory_artifacts,
        &manifest.filesystem_artifacts,
        &manifest.volume_barriers,
    ))
}

fn seal<S: Store>(
    store: &S,
    key: &DataKey,
    capture: &Capture,
    kind: MediaType,
    mut bytes: Zeroizing<Vec<u8>>,
) -> Result<(Artifact, S::Reader)> {
    let aad = chunk_aad(capture, kind, bytes.len() as u64)?;
    let sealed = key.seal(std::mem::take(&mut *bytes), &aad)?;
    let descriptor = Descriptor::of(&sealed, kind)?;
    let pin = store.put(&descriptor, &mut sealed.as_slice())?;
    Ok((
        Artifact {
            descriptor,
            nonce: hex::encode(&sealed[..12]),
        },
        pin,
    ))
}

/// Prepare a private, non-evicting origin. The receipt has no effect until
/// the whole directory has been published by the exclusive lineage owner.
pub(crate) fn prepare(
    store: &impl Store,
    point: SafePoint,
    image: Vec<u8>,
    keys: &dyn KeyProvider,
    signer: &Ed25519KeyPair,
) -> Result<Vec<u8>> {
    let image = Zeroizing::new(image);
    check_time(point.deadline)?;
    if store.scope() != point.capture.scope {
        return Err(Code::Forbidden);
    }
    if !(1..=FLASH_IMAGE_LIMIT).contains(&(image.len() as u64)) {
        return Err(Code::ResourceExhausted);
    }
    let capture = point.capture;
    let key = DataKey::generate()?;
    let (memory, _memory_pin) = seal(store, &key, &capture, MediaType::Memory, image)?;
    check_time(point.deadline)?;
    let (files, _files_pin) = seal(
        store,
        &key,
        &capture,
        MediaType::Filesystem,
        point.workspace,
    )?;
    let mut manifest = Manifest {
        profile: FlashProfile::v1(),
        capture,
        created_at_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Code::Unavailable)?
            .as_millis() as u64,
        encryption: Encryption {
            algorithm: "aes256_gcm".into(),
            key_id: keys.key_id().to_owned(),
            wrapped_key: String::new(),
        },
        memory_artifacts: vec![memory],
        filesystem_artifacts: vec![files],
        volume_barriers: Vec::new(),
    };
    let wrapped = keys.wrap(&key, &key_aad(&manifest)?)?;
    manifest.encryption.wrapped_key = hex::encode(wrapped);
    let bytes = manifest.sign(signer)?;
    let descriptor = Descriptor::of(&bytes, MediaType::Manifest)?;
    let _manifest_pin = store.put(&descriptor, &mut bytes.as_slice())?;
    check_time(point.deadline)?;
    let signature = signer.sign(&reference_aad(&capture, &descriptor)?);
    encode(&Receipt {
        snapshot_id: capture.snapshot_id,
        manifest: descriptor,
        signature: hex::encode(signature.as_ref()),
    })
}

impl Lineage {
    /// No publication until every object is synced and the broker has
    /// rechecked the live policy, exposure barrier and deadline.
    pub fn commit(
        &mut self,
        point: SafePoint,
        image: Vec<u8>,
        keys: &dyn KeyProvider,
        signer: &Ed25519KeyPair,
        revalidate: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        self.commit_evidence(point, image, keys, signer, revalidate)
            .map(|_| ())
    }

    /// The handoff identifier covers the exact signed receipt we produced,
    /// including the random snapshot ID and authenticated manifest reference.
    /// Return it only after durable publication of the entire checkpoint.
    pub fn commit_evidence(
        &mut self,
        point: SafePoint,
        image: Vec<u8>,
        keys: &dyn KeyProvider,
        signer: &Ed25519KeyPair,
        revalidate: impl FnOnce() -> Result<()>,
    ) -> Result<Digest> {
        let end = point.deadline;
        let mut image = Zeroizing::new(image);
        self.publish(
            point.capture.scope,
            |store| prepare(store, point, std::mem::take(&mut *image), keys, signer),
            || {
                revalidate()?;
                check_time(end)
            },
        )
    }
}
