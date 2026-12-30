//! Local cache for opaque, digest-addressed objects. The operator provides an
//! owner-only root on a local filesystem supporting flock and exclusive rename.
//! Only cooperating Orion processes under that dedicated account may write it.
mod admit;
mod evict;
mod pin;

pub use evict::Usage;
pub use pin::Pin;

use orion_artifacts::{Descriptor, Store};
use orion_domain::Scope;
use orion_errors::{Code, Result};
use rustix::{
    fs::{self, AtFlags, FileType, Mode, OFlags as F, RenameFlags},
    io::Errno,
};
use std::{
    fs::{File, TryLockError},
    io::Read,
    os::unix::fs::MetadataExt,
    path::Path,
};

/// Per partition. Committed and quarantined objects share one budget.
/// Concurrent in-flight reservations have an independent, equally sized cap.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_bytes: u64,
    pub max_objects: u32,
    pub reserve_bytes: u64,
}

pub struct Cas {
    dir: File,
    scope: Scope,
    limits: Limits,
    auto_evict: bool,
}

fn io<T>(_: T) -> Code {
    Code::Unavailable
}

fn directory() -> F {
    F::RDONLY | F::DIRECTORY | F::CLOEXEC | F::NOFOLLOW
}

fn private(dir: &File) -> Result<()> {
    let meta = dir.metadata().map_err(io)?;
    if meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o7777 != 0o700 {
        return Err(Code::Forbidden);
    }
    Ok(())
}

fn exclusive(file: &File) -> Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(_)) => Err(Code::Unavailable),
    }
}

impl Cas {
    /// A scope is selected by the trusted caller. Never accept a root or
    /// partition name from a tenant. Reopening also recovers interrupted puts.
    pub fn open(root: &Path, scope: Scope, limits: Limits) -> Result<Self> {
        Self::partition(root, scope, limits, true)
    }

    /// Open the separate local origin partition. Uploads cannot displace
    /// older objects, even after a restart. Deletion is always explicit.
    pub fn open_store(root: &Path, scope: Scope, limits: Limits) -> Result<Self> {
        Self::partition(root, scope, limits, false)
    }

    fn partition(root: &Path, scope: Scope, limits: Limits, auto_evict: bool) -> Result<Self> {
        if limits.max_bytes == 0 || !(1..=4096).contains(&limits.max_objects) {
            return Err(Code::InvalidArgument);
        }
        let parent = File::from(fs::open(root, directory(), Mode::empty()).map_err(io)?);
        private(&parent)?;
        let prefix = if auto_evict { "" } else { "origin-" };
        let name = format!("{prefix}{}-{}", scope.org, scope.project);
        match fs::mkdirat(&parent, name.as_str(), Mode::RWXU) {
            Ok(()) => parent.sync_all().map_err(io)?,
            Err(Errno::EXIST) => {}
            Err(_) => return Err(Code::Unavailable),
        }
        let dir = File::from(
            fs::openat(&parent, name.as_str(), directory(), Mode::empty())
                .map_err(|_| Code::Forbidden)?,
        );
        private(&dir)?;
        if dir.metadata().map_err(io)?.dev() != parent.metadata().map_err(io)?.dev() {
            return Err(Code::Forbidden);
        }
        let cache = Self {
            dir,
            scope,
            limits,
            auto_evict,
        };
        cache.scrub()?;
        Ok(cache)
    }

    // Reopen for an independent open-file description. Duplicating the fd
    // would share a lock between threads and allow concurrent mutation.
    fn transaction(&self) -> Result<File> {
        let guard = File::from(fs::openat(&self.dir, ".", directory(), Mode::empty()).map_err(io)?);
        guard.lock().map_err(io)?;
        Ok(guard)
    }

    fn file(&self, name: &str) -> Result<File> {
        let stat = fs::statat(&self.dir, name, AtFlags::SYMLINK_NOFOLLOW).map_err(|e| {
            if e == Errno::NOENT {
                Code::NotFound
            } else {
                Code::Unavailable
            }
        })?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
            return Err(Code::Forbidden);
        }
        let file = File::from(
            fs::openat(
                &self.dir,
                name,
                F::RDONLY | F::NONBLOCK | F::CLOEXEC | F::NOFOLLOW,
                Mode::empty(),
            )
            .map_err(|_| Code::Forbidden)?,
        );
        let meta = file.metadata().map_err(io)?;
        let mode = meta.mode() & 0o7777;
        let writing = name.starts_with(".stage-") && mode == 0o600;
        if !meta.is_file()
            || meta.nlink() != 1
            || meta.uid() != rustix::process::geteuid().as_raw()
            || (mode != 0o400 && !writing)
            || meta.dev() != self.dir.metadata().map_err(io)?.dev()
            || meta.ino() != stat.st_ino
        {
            return Err(Code::Forbidden);
        }
        Ok(file)
    }

    fn rename(&self, from: &str, to: &str) -> Result<()> {
        fs::renameat_with(&self.dir, from, &self.dir, to, RenameFlags::NOREPLACE).map_err(io)?;
        self.dir.sync_all().map_err(|_| Code::OutcomeUnknown)
    }

    fn remove(&self, name: &str) -> Result<()> {
        fs::unlinkat(&self.dir, name, AtFlags::empty()).map_err(io)?;
        self.dir.sync_all().map_err(io)
    }
}

impl Store for Cas {
    type Reader = Pin;
    fn scope(&self) -> Scope {
        self.scope
    }
    fn get(&self, descriptor: &Descriptor) -> Result<Pin> {
        let _guard = self.transaction()?;
        self.pin(descriptor)
    }
    fn put(&self, descriptor: &Descriptor, source: &mut dyn Read) -> Result<Pin> {
        self.admit(descriptor, source)
    }
}
