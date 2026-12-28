//! One serialized development activation. Never signal a process from persisted data.
use orion_protocol::Lease;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize, PartialEq, Debug)]
#[serde(deny_unknown_fields)]
struct Identity {
    boot: String,
    pid: u32,
    start: u64,
}
impl Identity {
    fn inspect(pid: u32) -> io::Result<Option<Self>> {
        if pid == 0 {
            return Err(ErrorKind::InvalidData.into());
        }
        let stat = match fs::read(format!("/proc/{pid}/stat")) {
            Ok(s) => s,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        // A process name can contain spaces or parentheses. Field 22 is
        // starttime. The first token after the last ')' is field 3.
        let text = String::from_utf8_lossy(&stat);
        let start = text
            .rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().nth(19))
            .and_then(|v| v.parse().ok())
            .ok_or(ErrorKind::InvalidData)?;
        let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id")?
            .trim()
            .to_owned();
        Ok(Some(Self { boot, pid, start }))
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    version: u8,
    process: Identity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    slot: Option<crate::isolation::Slot>,
    lease: Lease,
}

pub struct Journal {
    dir: File,
    path: PathBuf,
}
impl Journal {
    pub fn open(root: &Path) -> io::Result<Self> {
        match fs::DirBuilder::new().mode(0o700).create(root) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(
                (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::DIRECTORY).bits() as i32,
            )
            .open(root)?;
        let meta = dir.metadata()?;
        if meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o077 != 0 {
            return Err(ErrorKind::PermissionDenied.into());
        }
        dir.try_lock().map_err(io::Error::from)?;
        let path = PathBuf::from(format!(
            "/proc/self/fd/{}/orion-activation-v1.json",
            std::os::fd::AsRawFd::as_raw_fd(&dir)
        ));
        let journal = Self { dir, path };
        journal.recover()?;
        Ok(journal)
    }
    /// Only retire the fixed journal slot after the original identity is gone.
    /// A live or ambiguous entry blocks takeover, including after a crash.
    fn recover(&self) -> io::Result<()> {
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(
                (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32,
            )
            .open(&self.path)
        {
            Ok(f) => f,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        let m = file.metadata()?;
        if !m.is_file()
            || m.len() > 2048
            || m.nlink() != 1
            || m.uid() != rustix::process::geteuid().as_raw()
            || m.mode() & 0o077 != 0
        {
            return Err(ErrorKind::InvalidData.into());
        }
        let entry: Entry = serde_json::from_reader(file.take(2049))?;
        if !matches!((entry.version, entry.slot), (1, None) | (2, Some(_))) {
            return Err(ErrorKind::InvalidData.into());
        }
        if Identity::inspect(entry.process.pid)?.as_ref() == Some(&entry.process) {
            return Err(ErrorKind::AlreadyExists.into());
        }
        if let Some(slot) = entry.slot
            && slot.group().try_exists()?
        {
            return Err(ErrorKind::AlreadyExists.into());
        }
        fs::remove_file(&self.path)?;
        self.dir.sync_all()
    }
    pub fn begin(&self, pid: u32, lease: Lease) -> io::Result<()> {
        self.begin_slot(pid, lease, None)
    }
    pub fn begin_slot(
        &self,
        pid: u32,
        lease: Lease,
        slot: Option<crate::isolation::Slot>,
    ) -> io::Result<()> {
        let process = Identity::inspect(pid)?.ok_or(ErrorKind::NotFound)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&self.path)?;
        let bytes = serde_json::to_vec(&Entry {
            version: if slot.is_some() { 2 } else { 1 },
            slot,
            lease,
            process,
        })?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        self.dir.sync_all()
    }
    pub fn finish(&self) -> io::Result<()> {
        self.recover()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orion_domain::*;

    fn lease() -> Lease {
        Lease {
            scope: Scope {
                org: OrganizationId::generate(),
                project: ProjectId::generate(),
            },
            sandbox: SandboxId::generate(),
            generation: Generation::FIRST,
            fence: Fence::FIRST,
        }
    }
    #[test]
    fn refuses_live_ownership_and_recovers_reaped_child() {
        let path = std::env::temp_dir().join(RequestId::generate().to_string());
        let j = Journal::open(&path).unwrap();
        assert!(Journal::open(&path).is_err());
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("3")
            .spawn()
            .unwrap();
        j.begin(child.id(), lease()).unwrap();
        assert!(j.finish().is_err());
        drop(j);
        assert!(Journal::open(&path).is_err());
        child.kill().unwrap();
        child.wait().unwrap();
        let recovered = Journal::open(&path).unwrap();
        assert!(!recovered.path.exists());
        drop(recovered);
        fs::remove_dir(path).unwrap();
    }
    #[test]
    fn quarantine_corrupt_journal() {
        let path = std::env::temp_dir().join(RequestId::generate().to_string());
        let j = Journal::open(&path).unwrap();
        fs::write(&j.path, b"broken").unwrap();
        drop(j);
        assert!(Journal::open(&path).is_err());
        let slot = path.join("orion-activation-v1.json");
        assert_eq!(fs::read(&slot).unwrap(), b"broken");
        fs::remove_file(slot).unwrap();
        fs::remove_dir(path).unwrap();
    }
}
