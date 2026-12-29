//! A broker-owned flat UTF-8 mount. No guest-provided host paths.
#![cfg(target_os = "linux")]
use orion_errors::{Code, Result};
use rustix::fs::{self, Mode, OFlags as F, ResolveFlags as R};
use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
    time::Instant,
};

const MAX_FILES: usize = 32;
const MAX_BYTES: u64 = 16 * 1024;
#[derive(Default)]
pub struct Usage {
    pub operations: u64,
    pub read: u64,
    pub written: u64,
}
pub struct Mount {
    root: File,
    writable: bool,
    pub usage: Usage,
}
fn name(s: &str) -> Result<&str> {
    if s.len() > 96
        || s.is_empty()
        || s.starts_with('.')
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return Err(Code::InvalidArgument);
    }
    Ok(s)
}
fn deadline(end: Instant) -> Result<()> {
    if Instant::now() >= end {
        Err(Code::DeadlineExceeded)
    } else {
        Ok(())
    }
}
fn io<T>(_: T) -> Code {
    Code::Unavailable
}
fn mount_id(f: &File) -> Result<u64> {
    let flag = fs::StatxFlags::MNT_ID;
    let st = fs::statx(f, "", fs::AtFlags::EMPTY_PATH, flag).map_err(io)?;
    if st.stx_mask & flag.bits() == 0 {
        return Err(Code::Forbidden);
    }
    Ok(st.stx_mnt_id)
}
// Some service filters return ENOSYS for openat2. Only one verified component
// is permitted here. O_NOFOLLOW rejects final symlinks and magic links. Check
// the opened descriptor for a bind mount before reading a single byte.
fn flat_open(root: &File, path: &str) -> Result<File> {
    let fd = fs::openat(
        root,
        name(path)?,
        F::RDONLY | F::NOFOLLOW | F::CLOEXEC | F::NONBLOCK,
        Mode::empty(),
    )
    .map_err(resolve_error)?;
    let f = File::from(fd);
    if mount_id(&f)? != mount_id(root)? {
        return Err(Code::Forbidden);
    }
    Ok(f)
}
fn resolve_error(e: rustix::io::Errno) -> Code {
    if e == rustix::io::Errno::NOENT {
        Code::NotFound
    } else {
        Code::Forbidden
    }
}
impl Mount {
    /// The parent is private to the broker. One writer owns the entire root.
    pub fn open(path: &Path, writable: bool) -> Result<Self> {
        let root = File::from(
            fs::open(
                path,
                F::DIRECTORY | F::NOFOLLOW | F::CLOEXEC | F::RDONLY,
                Mode::empty(),
            )
            .map_err(io)?,
        );
        root.try_lock().map_err(|_| Code::Conflict)?;
        if writable {
            match fs::unlinkat(&root, ".pending", fs::AtFlags::empty()) {
                Ok(()) | Err(rustix::io::Errno::NOENT) => {}
                Err(_) => return Err(Code::Unavailable),
            }
        }
        Ok(Self {
            root,
            writable,
            usage: Usage::default(),
        })
    }
    fn file(&self, path: &str) -> Result<File> {
        let f = match fs::openat2(
            &self.root,
            name(path)?,
            F::RDONLY | F::NONBLOCK | F::CLOEXEC,
            Mode::empty(),
            R::BENEATH | R::NO_SYMLINKS | R::NO_MAGICLINKS | R::NO_XDEV,
        ) {
            Ok(fd) => File::from(fd),
            Err(rustix::io::Errno::NOSYS) => flat_open(&self.root, path)?,
            Err(e) => return Err(resolve_error(e)),
        };
        let meta = f.metadata().map_err(io)?;
        if !meta.is_file() || std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
            return Err(Code::Forbidden);
        }
        Ok(f)
    }
    pub fn read(&mut self, path: &str, max: usize, end: Instant) -> Result<String> {
        deadline(end)?;
        self.usage.operations += 1;
        if !(1..=2048).contains(&max) {
            return Err(Code::InvalidArgument);
        }
        let mut data = String::new();
        self.file(path)?
            .take((max + 1) as u64)
            .read_to_string(&mut data)
            .map_err(io)?;
        self.usage.read += data.len() as u64;
        if data.len() > max {
            return Err(Code::ResourceExhausted);
        }
        deadline(end)?;
        Ok(data)
    }
    fn reserve(&self, target: &str, bytes: usize) -> Result<()> {
        let mut size = bytes as u64;
        let mut count = 1;
        let dir = fs::Dir::read_from(&self.root).map_err(io)?;
        for entry in dir {
            let entry = entry.map_err(io)?;
            let item = entry.file_name().to_str().map_err(io)?;
            if matches!(item, "." | "..") {
                continue;
            }
            let len = self.file(item)?.metadata().map_err(io)?.len();
            if item != target {
                count += 1;
                size = size.saturating_add(len)
            }
            if size > MAX_BYTES || count > MAX_FILES {
                return Err(Code::ResourceExhausted);
            }
        }
        Ok(())
    }
    pub fn write(&mut self, path: &str, data: &str, end: Instant) -> Result<()> {
        deadline(end)?;
        self.usage.operations += 1;
        if !self.writable {
            return Err(Code::Forbidden);
        }
        if data.len() > 2048 {
            return Err(Code::PayloadTooLarge);
        }
        self.reserve(name(path)?, data.len())?;
        let mut file = File::from(
            fs::openat(
                &self.root,
                ".pending",
                F::CREATE | F::EXCL | F::WRONLY | F::CLOEXEC | F::NOFOLLOW,
                Mode::RUSR | Mode::WUSR,
            )
            .map_err(io)?,
        );
        let result = (|| {
            file.write_all(data.as_bytes()).map_err(io)?;
            file.sync_all().map_err(io)?;
            deadline(end)?;
            fs::renameat(&self.root, ".pending", &self.root, path).map_err(io)?;
            self.usage.written += data.len() as u64;
            self.barrier()
        })();
        if result.is_err() {
            let _ = fs::unlinkat(&self.root, ".pending", fs::AtFlags::empty());
        }
        result
    }
    pub fn barrier(&self) -> Result<()> {
        self.root.sync_all().map_err(|_| Code::OutcomeUnknown)
    }
}
#[cfg(test)]
#[path = "../../../tests/security/filesystem/mount.rs"]
mod tests;
