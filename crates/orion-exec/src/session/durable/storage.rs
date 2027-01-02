//! Single-writer journal in a dedicated, operator-provisioned directory.
//! All filenames below are constants and all state I/O is descriptor-relative.
use orion_errors::{Code, Result};
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags as F};
use std::{
    fs::{File, Metadata, TryLockError},
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

const CURRENT: &str = "replay.v1";
const STAGE: &str = ".replay.pending";
// Bound the whole directory to one sealed image and one transient replacement.
const MAX_IMAGE: u64 = 2 * 1024 * 1024;

fn io<T>(_: T) -> Code {
    Code::Unavailable
}

pub(super) struct Storage {
    dir: File,
    path: PathBuf,
    // Enforce continuity between successive writes in the live process.
    current: Option<Vec<u8>>,
    staged: bool,
}

impl Storage {
    pub fn open(root: &Path, create: bool) -> Result<Self> {
        let dir = File::from(
            fs::open(
                root,
                F::RDONLY | F::DIRECTORY | F::CLOEXEC | F::NOFOLLOW,
                Mode::empty(),
            )
            .map_err(|_| Code::Forbidden)?,
        );
        let mut store = Self {
            dir,
            path: root.to_owned(),
            current: None,
            staged: false,
        };
        store.verify_root()?;
        store.dir.try_lock().map_err(|e| match e {
            TryLockError::WouldBlock => Code::Conflict,
            TryLockError::Error(_) => Code::Unavailable,
        })?;
        for item in fs::Dir::read_from(&store.dir).map_err(io)? {
            let item = item.map_err(io)?;
            match item.file_name().to_str() {
                Ok("." | "..") => (),
                Ok(_) if create => return Err(Code::Conflict),
                Ok(CURRENT) => store.current = Some(store.read(CURRENT)?),
                Ok(STAGE) => {
                    store.read(STAGE)?;
                    store.staged = true;
                }
                _ => return Err(Code::Forbidden),
            }
        }
        if !create && store.current.is_none() {
            return Err(Code::OutcomeUnknown);
        }
        Ok(store)
    }

    fn verify_root(&self) -> Result<Metadata> {
        let m = self.dir.metadata().map_err(io)?;
        let path = self.path.symlink_metadata().map_err(io)?;
        if !path.is_dir()
            || (m.dev(), m.ino()) != (path.dev(), path.ino())
            || m.uid() != rustix::process::geteuid().as_raw()
            || m.mode() & 0o7777 != 0o700
        {
            return Err(Code::Forbidden);
        }
        Ok(m)
    }

    pub fn aad(&self) -> Result<String> {
        let root = self.verify_root()?;
        Ok(format!(
            "orion.exec.replay.v1\0{}:{}",
            root.dev(),
            root.ino()
        ))
    }

    fn read(&self, name: &str) -> Result<Vec<u8>> {
        let stat = fs::statat(&self.dir, name, AtFlags::SYMLINK_NOFOLLOW).map_err(io)?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
            return Err(Code::Forbidden);
        }
        let file = File::from(
            fs::openat(
                &self.dir,
                name,
                F::RDONLY | F::CLOEXEC | F::NOFOLLOW | F::NONBLOCK,
                Mode::empty(),
            )
            .map_err(io)?,
        );
        let m = file.metadata().map_err(io)?;
        if !m.is_file()
            || m.dev() != self.verify_root()?.dev()
            || m.ino() != stat.st_ino
            || m.uid() != rustix::process::geteuid().as_raw()
            || m.nlink() != 1
            || m.mode() & 0o7777 != 0o600
            || m.len() > MAX_IMAGE
        {
            return Err(Code::Forbidden);
        }
        let mut bytes = Vec::with_capacity(m.len() as usize);
        file.take(MAX_IMAGE + 1)
            .read_to_end(&mut bytes)
            .map_err(io)?;
        if bytes.len() as u64 != m.len() {
            return Err(Code::OutcomeUnknown);
        }
        Ok(bytes)
    }

    pub fn load(&self) -> Result<Vec<u8>> {
        let bytes = self.read(CURRENT)?;
        if self.current.as_ref() != Some(&bytes) {
            return Err(Code::OutcomeUnknown);
        }
        Ok(bytes)
    }

    pub fn publish(&mut self, bytes: Vec<u8>) -> Result<()> {
        if bytes.len() as u64 > MAX_IMAGE {
            return Err(Code::ResourceExhausted);
        }
        self.verify_root()?;
        if self.current.is_some() {
            self.load()?;
        }
        // Recovery authenticated the committed state before reaching here.
        // No worker can have observed an intent left only in staging.
        if self.staged {
            fs::unlinkat(&self.dir, STAGE, AtFlags::empty()).map_err(io)?;
            self.staged = false;
        }
        let mut file = File::from(
            fs::openat(
                &self.dir,
                STAGE,
                F::WRONLY | F::CLOEXEC | F::CREATE | F::EXCL | F::NOFOLLOW,
                Mode::RUSR | Mode::WUSR,
            )
            .map_err(io)?,
        );
        file.write_all(&bytes).map_err(io)?;
        file.sync_all().map_err(io)?;
        if self.read(STAGE)? != bytes {
            return Err(Code::OutcomeUnknown);
        }
        fs::renameat(&self.dir, STAGE, &self.dir, CURRENT).map_err(io)?;
        self.dir.sync_all().map_err(|_| Code::OutcomeUnknown)?;
        self.current = Some(bytes);
        Ok(())
    }
}
