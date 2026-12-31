use crate::{
    CheckpointContext, Lineage, cache_verified,
    commit::{Receipt, chunk_aad, key_aad, reference_aad},
    eligibility::{WORKSPACE_LIMIT, check_time},
};
use orion_artifacts::{Digest, MediaType, Store, copy_verified};
use orion_crypto::KeyProvider;
use orion_domain::Fence;
use orion_errors::{Code, Result};
use ring::signature::{ED25519, UnparsedPublicKey};
use std::time::Instant;
use zeroize::Zeroizing;

pub struct RestoreCheck<'a> {
    pub destination: CheckpointContext,
    pub workspace: &'a [u8],
    pub keys: &'a dyn KeyProvider,
    pub public_key: &'a [u8],
    pub deadline: Instant,
}

fn invalid<T>(_: T) -> Code {
    Code::IncompatibleTemplate
}

pub(crate) fn load(
    origin: &impl Store,
    cache: &impl Store,
    receipt: &[u8],
    check: &RestoreCheck<'_>,
) -> Result<Zeroizing<Vec<u8>>> {
    check_time(check.deadline)?;
    if !(1..=4096).contains(&receipt.len())
        || !(1..=WORKSPACE_LIMIT).contains(&check.workspace.len())
    {
        return Err(Code::IncompatibleTemplate);
    }
    let record: Receipt = serde_json::from_slice(receipt).map_err(invalid)?;
    if serde_json::to_vec(&record).map_err(invalid)? != receipt
        || record.manifest.media_type() != MediaType::Manifest
        || record.signature.len() != 128
        || record.signature.bytes().any(|b| b.is_ascii_uppercase())
    {
        return Err(Code::IncompatibleTemplate);
    }
    let expected = check.destination.source(record.snapshot_id)?;
    let signature = hex::decode(record.signature).map_err(invalid)?;
    UnparsedPublicKey::new(&ED25519, check.public_key)
        .verify(&reference_aad(&expected, &record.manifest)?, &signature)
        .map_err(|_| Code::Forbidden)?;
    let mut pinned = cache_verified(origin, cache, &record.manifest, check.public_key, &expected)?;
    let manifest = pinned.verified().manifest();
    // This backend has one serialized machine image and a flat private
    // workspace. Never ignore extra state that the backend cannot restore.
    if manifest.memory_artifacts.len() != 1
        || manifest.filesystem_artifacts.len() != 1
        || !manifest.volume_barriers.is_empty()
        || manifest.filesystem_artifacts[0].descriptor.payload_size()
            != check.workspace.len() as u64
    {
        return Err(Code::IncompatibleTemplate);
    }
    check_time(check.deadline)?;
    let encryption = &manifest.encryption;
    let key = check.keys.unwrap(
        &encryption.key_id,
        &hex::decode(&encryption.wrapped_key).map_err(invalid)?,
        &key_aad(manifest)?,
    )?;
    let mut image = None;
    for (part, reader) in pinned.readers() {
        check_time(check.deadline)?;
        let descriptor = part.descriptor;
        let mut bytes = Vec::with_capacity(descriptor.size() as usize);
        copy_verified(&descriptor, reader, &mut bytes)?;
        let plain = key.open(
            bytes,
            &chunk_aad(
                &expected,
                descriptor.media_type(),
                descriptor.payload_size(),
            )?,
        )?;
        match descriptor.media_type() {
            MediaType::Memory => image = Some(plain),
            MediaType::Filesystem if plain.as_slice() == check.workspace => {}
            _ => return Err(Code::IncompatibleTemplate),
        }
    }
    check_time(check.deadline)?;
    image.ok_or(Code::IncompatibleTemplate)
}

impl Lineage {
    /// A managed handoff advances one fence. Authenticate every original
    /// manifest and chunk against the source fence from the broker's register,
    /// and require the destination authority to commit before consumption.
    pub fn restore_handoff(
        &mut self,
        mut check: RestoreCheck<'_>,
        source: Fence,
        evidence: [u8; 32],
        advance: impl FnOnce() -> Result<()>,
    ) -> Result<Zeroizing<Vec<u8>>> {
        check_time(check.deadline)?;
        if source.next()? != check.destination.fence {
            return Err(Code::StaleFence);
        }
        check.destination.fence = source;
        self.consume(
            check.destination.scope,
            |origin, receipt| {
                if Digest::of(receipt).as_bytes() != &evidence {
                    return Err(Code::StaleFence);
                }
                load(origin, origin, receipt, &check)
            },
            || {
                check_time(check.deadline)?;
                advance()?;
                check_time(check.deadline)
            },
        )
    }

    /// One-use release. A verified image may cross the broker channel only
    /// after the durable reference has been consumed and the directory synced.
    pub fn restore(
        &mut self,
        check: &RestoreCheck<'_>,
        revalidate: impl FnOnce() -> Result<()>,
    ) -> Result<Zeroizing<Vec<u8>>> {
        check_time(check.deadline)?;
        self.consume(
            check.destination.scope,
            |origin, receipt| load(origin, origin, receipt, check),
            || {
                revalidate()?;
                check_time(check.deadline)
            },
        )
    }
}
