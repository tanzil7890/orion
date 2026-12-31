//! Broker-private writer register for same-host managed checkpoints.
//! Independent of the controller database, agent journal and checkpoint tree.
//! Keep a locked directory per identity even after all VM data is removed.
use orion_domain::{Fence, Generation};
use orion_errors::{Code, Result};
use orion_protocol::Lease;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use rustix::fs::{self as unix, Mode, OFlags as F};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};

pub const REGISTRY: &str = ".managed";
const MAX_IDENTITIES: usize = 4096;
const DOMAIN: &[u8] = b"orion.flash.storage-authority.v1\0";
const RECORD: &str = "authority";
const PENDING: &str = "authority.pending";

#[derive(Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Writer {
    pub lease: Lease,
    pub assignment: [u8; 32],
}

impl Writer {
    pub fn name(self) -> String {
        let l = self.lease;
        format!("{}-{}-{}", l.scope.org, l.scope.project, l.sandbox)
    }
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
enum Phase {
    Active,
    Published([u8; 32]),
    Retired,
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    writer: Writer,
    phase: Phase,
}

pub struct Authority {
    directory: File,
    path: PathBuf,
    record: Record,
}

fn unavailable<T>(_: T) -> Code {
    Code::Unavailable
}

fn sync(f: &File) -> Result<()> {
    f.sync_all().map_err(|_| Code::OutcomeUnknown)
}

fn private(path: &Path) -> Result<File> {
    let fd = unix::open(
        path,
        F::DIRECTORY | F::NOFOLLOW | F::CLOEXEC | F::RDONLY,
        Mode::empty(),
    )
    .map_err(|_| Code::Forbidden)?;
    let file = File::from(fd);
    let meta = file.metadata().map_err(unavailable)?;
    if meta.mode() & 0o7777 != 0o700 || meta.uid() != rustix::process::geteuid().as_raw() {
        return Err(Code::Forbidden);
    }
    Ok(file)
}

fn lock(path: &Path) -> Result<File> {
    let file = private(path)?;
    file.try_lock().map_err(|_| Code::Conflict)?;
    Ok(file)
}

fn encode(record: Record) -> Result<Vec<u8>> {
    let mut bytes = DOMAIN.to_vec();
    serde_json::to_writer(&mut bytes, &record).map_err(|_| Code::Internal)?;
    Ok(bytes)
}

fn read(directory: &File, signer: &Ed25519KeyPair) -> Result<Record> {
    // An interrupted transition is ambiguous. Do not attempt to restore,
    // finish, or roll back a transfer on the strength of the old record.
    if !matches!(
        unix::statat(directory, PENDING, unix::AtFlags::SYMLINK_NOFOLLOW),
        Err(rustix::io::Errno::NOENT)
    ) {
        return Err(Code::OutcomeUnknown);
    }
    let file = File::from(
        unix::openat(
            directory,
            RECORD,
            F::RDONLY | F::NOFOLLOW | F::NONBLOCK | F::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| Code::Forbidden)?,
    );
    let meta = file.metadata().map_err(unavailable)?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.mode() & 0o7777 != 0o400
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.dev() != directory.metadata().map_err(unavailable)?.dev()
        || !(65..=2048).contains(&meta.len())
    {
        return Err(Code::Forbidden);
    }
    let mut data = Vec::new();
    file.take(meta.len() + 1)
        .read_to_end(&mut data)
        .map_err(unavailable)?;
    if data.len() as u64 != meta.len() {
        return Err(Code::Forbidden);
    }
    let (signature, body) = data.split_at(64);
    UnparsedPublicKey::new(&ED25519, signer.public_key())
        .verify(body, signature)
        .map_err(|_| Code::Forbidden)?;
    let record: Record = serde_json::from_slice(body.strip_prefix(DOMAIN).ok_or(Code::Forbidden)?)
        .map_err(|_| Code::Forbidden)?;
    if encode(record)? != body {
        return Err(Code::Forbidden);
    }
    Ok(record)
}

impl Authority {
    pub fn create(base: &Path, writer: Writer, signer: &Ed25519KeyPair) -> Result<Self> {
        if writer.lease.generation != Generation::FIRST
            || writer.lease.fence != Fence::FIRST.next()?
            || writer.assignment == [0; 32]
        {
            return Err(Code::StaleFence);
        }
        let registry = base.join(REGISTRY);
        match fs::DirBuilder::new().mode(0o700).create(&registry) {
            Ok(()) => sync(&File::open(base).map_err(unavailable)?)?,
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
            Err(err) => return Err(unavailable(err)),
        }
        let parent = lock(&registry)?;
        if fs::read_dir(&registry)
            .map_err(unavailable)?
            .take(MAX_IDENTITIES)
            .count()
            == MAX_IDENTITIES
        {
            return Err(Code::ResourceExhausted);
        }
        // Never reuse an existing directory, including an interrupted create.
        let path = registry.join(writer.name());
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|err| {
                if err.kind() == ErrorKind::AlreadyExists {
                    Code::StaleFence
                } else {
                    Code::Unavailable
                }
            })?;
        sync(&parent)?;
        let record = Record {
            writer,
            phase: Phase::Active,
        };
        let mut authority = Self {
            directory: lock(&path)?,
            path,
            record,
        };
        authority.persist(record, signer)?;
        Ok(authority)
    }

    pub fn resume(
        base: &Path,
        target: Writer,
        evidence: [u8; 32],
        signer: &Ed25519KeyPair,
    ) -> Result<Self> {
        let registry = base.join(REGISTRY);
        private(&registry)?;
        let path = registry.join(target.name());
        let directory = lock(&path)?;
        let record = read(&directory, signer)?;
        let authority = Self {
            directory,
            path,
            record,
        };
        authority.require_handoff(target, evidence)?;
        Ok(authority)
    }

    fn require_handoff(&self, target: Writer, evidence: [u8; 32]) -> Result<()> {
        let source = self.record.writer;
        if self.record.phase != Phase::Published(evidence)
            || evidence == [0; 32]
            || target.assignment == [0; 32]
            || source.assignment == target.assignment
            || target.lease
                != (Lease {
                    generation: source.lease.generation.next()?.next()?,
                    fence: source.lease.fence.next()?,
                    ..source.lease
                })
        {
            return Err(Code::StaleFence);
        }
        Ok(())
    }

    pub fn source_fence(&self) -> Fence {
        self.record.writer.lease.fence
    }

    fn current(&self, signer: &Ed25519KeyPair) -> Result<()> {
        let locked = self.directory.metadata().map_err(unavailable)?;
        let actual = private(&self.path)?.metadata().map_err(unavailable)?;
        if locked.dev() != actual.dev()
            || locked.ino() != actual.ino()
            || read(&self.directory, signer)? != self.record
        {
            return Err(Code::StaleFence);
        }
        Ok(())
    }

    fn persist(&mut self, next: Record, signer: &Ed25519KeyPair) -> Result<()> {
        let body = encode(next)?;
        let mut file = File::from(
            unix::openat(
                &self.directory,
                PENDING,
                F::CREATE | F::EXCL | F::WRONLY | F::NOFOLLOW | F::CLOEXEC,
                Mode::RUSR,
            )
            .map_err(unavailable)?,
        );
        file.write_all(signer.sign(&body).as_ref())
            .map_err(unavailable)?;
        file.write_all(&body).map_err(unavailable)?;
        sync(&file)?;
        unix::renameat(&self.directory, PENDING, &self.directory, RECORD).map_err(unavailable)?;
        sync(&self.directory)?;
        self.record = next;
        self.current(signer)
    }

    pub fn active(&self, writer: Writer, signer: &Ed25519KeyPair) -> Result<()> {
        if self.record.writer != writer || self.record.phase != Phase::Active {
            return Err(Code::StaleFence);
        }
        self.current(signer)
    }

    pub fn publish(
        &mut self,
        writer: Writer,
        evidence: [u8; 32],
        signer: &Ed25519KeyPair,
    ) -> Result<()> {
        self.active(writer, signer)?;
        if evidence == [0; 32] {
            return Err(Code::InvalidArgument);
        }
        self.persist(
            Record {
                writer,
                phase: Phase::Published(evidence),
            },
            signer,
        )
    }

    pub fn advance(
        &mut self,
        target: Writer,
        evidence: [u8; 32],
        signer: &Ed25519KeyPair,
    ) -> Result<()> {
        self.require_handoff(target, evidence)?;
        self.current(signer)?;
        self.persist(
            Record {
                writer: target,
                phase: Phase::Active,
            },
            signer,
        )
    }

    pub fn retire(&mut self, writer: Writer, signer: &Ed25519KeyPair) -> Result<()> {
        self.active(writer, signer)?;
        self.persist(
            Record {
                writer,
                phase: Phase::Retired,
            },
            signer,
        )
    }
}

#[cfg(test)]
#[path = "../../../tests/conformance/capabilities/authority.rs"]
mod tests;
