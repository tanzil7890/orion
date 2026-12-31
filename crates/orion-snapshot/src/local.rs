//! Same-host publication under the broker's exclusive lineage lease.
//! Only a directory named checkpoint with a valid ready receipt is consumable.
use orion_artifacts::{Digest, MAX_BLOB, MAX_MANIFEST};
use orion_cas::{Cas, Limits};
use orion_domain::Scope;
use orion_errors::{Code, Result};
use rustix::{
    fs::{self, AtFlags, FileType, Mode, OFlags as F, RenameFlags},
    io::Errno,
};
use std::{
    fs::{File, TryLockError},
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

const PENDING: &str = "checkpoint.pending";
const CHECKPOINT: &str = "checkpoint";
const READY: &str = "ready";
const LEGACY: &str = "state";
const MAX_RECEIPT: u64 = 4096;
const LIMITS: Limits = Limits {
    max_bytes: MAX_BLOB + MAX_MANIFEST,
    max_objects: 3,
    reserve_bytes: 1024 * 1024,
};

fn io<T>(_: T) -> Code {
    Code::Unavailable
}

fn sync(file: &File) -> Result<()> {
    file.sync_all().map_err(|_| Code::OutcomeUnknown)
}

fn exclusive(file: &File) -> Result<()> {
    file.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => Code::Conflict,
        TryLockError::Error(_) => Code::Unavailable,
    })
}

fn directory() -> F {
    F::RDONLY | F::DIRECTORY | F::NOFOLLOW | F::CLOEXEC
}

fn private(file: &File) -> Result<()> {
    let meta = file.metadata().map_err(io)?;
    if meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o7777 != 0o700 {
        return Err(Code::Forbidden);
    }
    Ok(())
}

fn child(parent: &File, name: &str) -> Result<File> {
    let fd = fs::openat(parent, name, directory(), Mode::empty()).map_err(|e| match e {
        Errno::NOENT => Code::NotFound,
        _ => Code::Forbidden,
    })?;
    let dir = File::from(fd);
    private(&dir)?;
    if dir.metadata().map_err(io)?.dev() != parent.metadata().map_err(io)?.dev() {
        return Err(Code::Forbidden);
    }
    Ok(dir)
}

fn exists(dir: &File, name: &str) -> Result<bool> {
    match fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => Ok(true),
        Err(Errno::NOENT) => Ok(false),
        Err(_) => Err(Code::Unavailable),
    }
}

fn regular(dir: &File, name: &str, writable: bool) -> Result<File> {
    let stat = fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW).map_err(io)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
        return Err(Code::Forbidden);
    }
    let file = File::from(
        fs::openat(
            dir,
            name,
            F::RDONLY | F::CLOEXEC | F::NOFOLLOW | F::NONBLOCK,
            Mode::empty(),
        )
        .map_err(|_| Code::Forbidden)?,
    );
    let meta = file.metadata().map_err(io)?;
    let mode = meta.mode() & 0o7777;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.ino() != stat.st_ino
        || meta.dev() != dir.metadata().map_err(io)?.dev()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || !(mode == 0o400 || (writable && mode == 0o600))
    {
        return Err(Code::Forbidden);
    }
    Ok(file)
}

fn entries(dir: &File, max: usize) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for item in fs::Dir::read_from(dir).map_err(io)? {
        let item = item.map_err(io)?;
        let name = item.file_name().to_str().map_err(|_| Code::Forbidden)?;
        if !matches!(name, "." | "..") {
            if names.len() == max {
                return Err(Code::Forbidden);
            }
            names.push(name.to_owned());
        }
    }
    Ok(names)
}

fn receipt(dir: &File) -> Result<Vec<u8>> {
    let file = regular(dir, READY, false)?;
    let len = file.metadata().map_err(io)?.len();
    if !(1..=MAX_RECEIPT).contains(&len) {
        return Err(Code::IncompatibleTemplate);
    }
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(len + 1).read_to_end(&mut bytes).map_err(io)?;
    if bytes.len() as u64 != len {
        return Err(Code::IncompatibleTemplate);
    }
    Ok(bytes)
}

fn partition(scope: Scope) -> String {
    format!("origin-{}-{}", scope.org, scope.project)
}

/// The broker retains this lease for the entire session, including discard.
pub struct Lineage {
    root: File,
    path: PathBuf,
}

impl Lineage {
    /// Only the private root is required to open. A damaged checkpoint must
    /// never prevent the broker from acquiring ownership for deletion.
    pub fn open(root: &Path) -> Result<Self> {
        let file =
            File::from(fs::open(root, directory(), Mode::empty()).map_err(|_| Code::Forbidden)?);
        private(&file)?;
        exclusive(&file)?;
        Ok(Self {
            root: file,
            path: root.to_owned(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Verify ownership before a path-based operation such as CAS access or
    /// removing an empty managed lineage. Reject even a private replacement.
    pub fn current(&self) -> Result<()> {
        private(&self.root)?;
        let locked = self.root.metadata().map_err(io)?;
        let current = self.path.symlink_metadata().map_err(io)?;
        if current.dev() != locked.dev() || current.ino() != locked.ino() {
            return Err(Code::Forbidden);
        }
        Ok(())
    }

    pub fn legacy(&self) -> Result<bool> {
        match self.legacy_file() {
            Ok(_) => Ok(true),
            Err(Code::NotFound) => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub fn legacy_file(&self) -> Result<File> {
        self.current()?;
        if !exists(&self.root, LEGACY)? {
            return Err(Code::NotFound);
        }
        if exists(&self.root, CHECKPOINT)? || exists(&self.root, PENDING)? {
            return Err(Code::Forbidden);
        }
        regular(&self.root, LEGACY, true)
    }

    fn still_owned(&self, name: &str, dir: &File) -> Result<()> {
        self.current()?;
        if child(&self.root, name)?.metadata().map_err(io)?.ino()
            != dir.metadata().map_err(io)?.ino()
            || exists(&self.root, LEGACY)?
        {
            return Err(Code::Forbidden);
        }
        Ok(())
    }

    // Never traverse arbitrary subtrees. Pending may contain an interrupted
    // staging file or an incomplete receipt. Neither is a publication.
    fn remove(&self, name: &str, scope: Scope) -> Result<()> {
        let dir = child(&self.root, name)?;
        let origin = partition(scope);
        for entry in entries(&dir, 2)? {
            if entry == READY && name == PENDING {
                let ready = regular(&dir, READY, false)?;
                exclusive(&ready)?;
                fs::unlinkat(&dir, READY, AtFlags::empty()).map_err(io)?;
            } else if entry == origin {
                let objects = child(&dir, &origin)?;
                // Match the CAS transaction lock and retain every exclusive
                // pin until all removals finish. Never unlink a live reader.
                exclusive(&objects)?;
                let files = entries(&objects, 2 * LIMITS.max_objects as usize)?;
                let mut locks = Vec::with_capacity(files.len());
                for name in &files {
                    let file = regular(&objects, name, true)?;
                    exclusive(&file)?;
                    locks.push(file);
                }
                for file in files {
                    fs::unlinkat(&objects, file.as_str(), AtFlags::empty()).map_err(io)?;
                }
                fs::unlinkat(&dir, origin.as_str(), AtFlags::REMOVEDIR).map_err(io)?;
            } else {
                return Err(Code::Forbidden);
            }
        }
        fs::unlinkat(&self.root, name, AtFlags::REMOVEDIR).map_err(io)?;
        sync(&self.root)
    }

    pub(crate) fn publish(
        &mut self,
        scope: Scope,
        prepare: impl FnOnce(&Cas) -> Result<Vec<u8>>,
        authorize: impl FnOnce() -> Result<()>,
    ) -> Result<Digest> {
        if self.legacy()? || exists(&self.root, CHECKPOINT)? {
            return Err(Code::Conflict);
        }
        if exists(&self.root, PENDING)? {
            self.remove(PENDING, scope)?;
        }
        fs::mkdirat(&self.root, PENDING, Mode::RWXU).map_err(io)?;
        let commit = (|| {
            let dir = child(&self.root, PENDING)?;
            let store = Cas::open_store(&self.path.join(PENDING), scope, LIMITS)?;
            let bytes = prepare(&store)?;
            if !(1..=MAX_RECEIPT).contains(&(bytes.len() as u64)) {
                return Err(Code::InvalidArgument);
            }
            let mut ready = File::from(
                fs::openat(
                    &dir,
                    READY,
                    F::CREATE | F::EXCL | F::WRONLY | F::CLOEXEC | F::NOFOLLOW,
                    Mode::RUSR,
                )
                .map_err(io)?,
            );
            ready.write_all(&bytes).map_err(io)?;
            sync(&ready)?;
            sync(&dir)?;
            authorize()?;
            self.still_owned(PENDING, &dir)?;
            if receipt(&dir)? != bytes {
                return Err(Code::Forbidden);
            }
            fs::renameat_with(
                &self.root,
                PENDING,
                &self.root,
                CHECKPOINT,
                RenameFlags::NOREPLACE,
            )
            .map_err(|error| {
                if error == Errno::EXIST {
                    Code::Conflict
                } else {
                    Code::Unavailable
                }
            })?;
            Ok(Digest::of(&bytes))
        })();
        if let Err(code) = commit {
            self.remove(PENDING, scope)?;
            return Err(code);
        }
        // The rename succeeded. A failed parent sync must never roll it back.
        sync(&self.root)?;
        commit
    }

    pub(crate) fn consume<T>(
        &mut self,
        scope: Scope,
        verify: impl FnOnce(&Cas, &[u8]) -> Result<T>,
        authorize: impl FnOnce() -> Result<()>,
    ) -> Result<T> {
        if self.legacy()? || exists(&self.root, PENDING)? {
            return Err(Code::Forbidden);
        }
        let dir = child(&self.root, CHECKPOINT)?;
        let origin = partition(scope);
        if entries(&dir, 2)?.len() != 2 || !exists(&dir, READY)? || !exists(&dir, &origin)? {
            return Err(Code::IncompatibleTemplate);
        }
        let objects = child(&dir, &origin)?;
        // Enforce the aggregate byte budget before the CAS scrubs and hashes.
        let mut remaining = LIMITS.max_bytes;
        for name in entries(&objects, LIMITS.max_objects as usize)? {
            let len = regular(&objects, &name, false)?
                .metadata()
                .map_err(io)?
                .len();
            if !(1..=MAX_BLOB).contains(&len) || len > remaining {
                return Err(Code::IncompatibleTemplate);
            }
            remaining -= len;
        }
        let bytes = receipt(&dir)?;
        let store = Cas::open_store(&self.path.join(CHECKPOINT), scope, LIMITS)?;
        let usage = store.usage()?;
        if usage.staged_objects != 0
            || usage.quarantined_objects != 0
            || usage.bytes > LIMITS.max_bytes
        {
            return Err(Code::IncompatibleTemplate);
        }
        let result = verify(&store, &bytes)?;
        authorize()?;
        self.still_owned(CHECKPOINT, &dir)?;
        if exists(&self.root, PENDING)? || receipt(&dir)? != bytes {
            return Err(Code::Forbidden);
        }
        // Consume durably before returning any data. A crash from this point
        // can lose the checkpoint, but cannot authorize a second delivery.
        fs::unlinkat(&dir, READY, AtFlags::empty()).map_err(|_| Code::OutcomeUnknown)?;
        sync(&dir)?;
        self.remove(CHECKPOINT, scope)
            .map_err(|_| Code::OutcomeUnknown)?;
        Ok(result)
    }
}

#[cfg(test)]
#[path = "../../../tests/chaos/snapshot-commit/interruption.rs"]
mod tests;
