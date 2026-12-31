//! One bounded history entry per sandbox. The last durable intent is
//! retained across failures, including crashes between effect and receipt.
//! Only the dedicated node account may modify this local filesystem.
use super::*;
use orion_domain::SandboxId;
use orion_protocol::MAX_FRAME;
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags as F};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs::{File, TryLockError},
    io::{Read, Write},
    os::unix::fs::MetadataExt,
};

const STAGE: &str = ".activation.pending";
const MAX_ENTRIES: usize = 1024;
// A stored assignment also retains the controller's signed opening command.
const MAX_RECORD: u64 = (4 * 4 * MAX_FRAME + 128) as u64;
type Key = (Scope, SandboxId);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin: Option<Vec<u8>>,
    intent: Vec<u8>,
    // Preserve proof of the mutating command even if a later inspection
    // replaces its receipt. Always verify the exact challenge and ticket.
    response_to: Option<Vec<u8>>,
    receipt: Option<Vec<u8>>,
}

pub(super) struct Entry {
    pub command: Command,
    pub outcome: Outcome,
    origin: Option<Vec<u8>>,
    intent: Vec<u8>,
}

impl Entry {
    pub fn stored(&self) -> bool {
        self.origin.is_some()
    }
}

impl Record {
    fn validate_origin(&self, node: &Node, control: [u8; 32], cmd: &Command) -> Result<()> {
        match (self.version, &self.origin) {
            (1, None)
                if !matches!(
                    cmd.action,
                    Action::StartStored | Action::Resume { .. } | Action::Hibernate
                ) =>
            {
                Ok(())
            }
            (2, Some(bytes)) => {
                let start = verify::<Command>(control, bytes)?;
                validate(node, &start)?;
                if !matches!(start.action, Action::StartStored | Action::Resume { .. })
                    || (start.lease, start.scope, start.digest)
                        != (cmd.lease, cmd.scope, cmd.digest)
                    || (start != *cmd
                        && !matches!(cmd.action, Action::Renew | Action::Stop | Action::Hibernate))
                {
                    return Err(Code::Forbidden);
                }
                Ok(())
            }
            _ => Err(Code::Forbidden),
        }
    }
}

pub(super) struct Journal {
    dir: File,
    pub entries: HashMap<Key, Entry>,
    uncertain: bool,
}

fn name((scope, id): Key) -> String {
    format!("{}-{}-{id}.json", scope.org, scope.project)
}

fn io<T>(_: T) -> Code {
    Code::Unavailable
}

fn open_record(dir: &File, name: &str) -> Result<File> {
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
    if !meta.is_file()
        || meta.ino() != stat.st_ino
        || meta.nlink() != 1
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o7777 != 0o600
        || meta.dev() != dir.metadata().map_err(io)?.dev()
        || meta.len() > MAX_RECORD
    {
        return Err(Code::Forbidden);
    }
    Ok(file)
}

impl Journal {
    pub fn open(root: &Path, node: &Node, control: [u8; 32], public: [u8; 32]) -> Result<Self> {
        let dir = File::from(
            fs::open(
                root,
                F::RDONLY | F::DIRECTORY | F::CLOEXEC | F::NOFOLLOW,
                Mode::empty(),
            )
            .map_err(|_| Code::Forbidden)?,
        );
        let meta = dir.metadata().map_err(io)?;
        if meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o7777 != 0o700 {
            return Err(Code::Forbidden);
        }
        dir.try_lock().map_err(|e| match e {
            TryLockError::WouldBlock => Code::Conflict,
            TryLockError::Error(_) => Code::Unavailable,
        })?;
        let mut entries = HashMap::new();
        let mut staged = false;
        for item in fs::Dir::read_from(&dir).map_err(io)? {
            let item = item.map_err(io)?;
            let filename = item.file_name().to_str().map_err(|_| Code::Forbidden)?;
            if matches!(filename, "." | "..") {
                continue;
            }
            let file = open_record(&dir, filename)?;
            if filename == STAGE {
                staged = true;
                continue;
            }
            if entries.len() >= MAX_ENTRIES {
                return Err(Code::ResourceExhausted);
            }
            let raw: Record = serde_json::from_reader(file.take(MAX_RECORD + 1))
                .map_err(|_| Code::InvalidArgument)?;
            let command = verify::<Command>(control, &raw.intent)?;
            validate(node, &command)?;
            let key = (command.scope, command.lease.sandbox);
            raw.validate_origin(node, control, &command)?;
            if filename != name(key) {
                return Err(Code::Forbidden);
            }
            let outcome = if let Some(receipt) = raw.receipt {
                let r = verify::<Receipt>(public, &receipt)?;
                let request = match raw.response_to {
                    Some(bytes) => {
                        let request = verify::<Command>(control, &bytes)?;
                        validate(node, &request)?;
                        // A pre-renewal inspection can fail before a new
                        // intent is published. Preserve the previous intent.
                        if !matches!(request.action, Action::Inspect | Action::Renew) {
                            return Err(Code::Forbidden);
                        }
                        request
                    }
                    None => command,
                };
                if r.command != request
                    || r.command.lease != command.lease
                    || r.command.scope != command.scope
                    || r.command.digest != command.digest
                    || matches!(r.outcome, Outcome::Hibernated { checkpoint }
                        if command.action != Action::Hibernate || checkpoint == [0; 32]
                            || !matches!(request.action, Action::Hibernate | Action::Inspect))
                    || (raw.origin.is_some()
                        && r.outcome == Outcome::Stopped
                        && command.action != Action::Stop)
                {
                    return Err(Code::Forbidden);
                }
                r.outcome
            } else if raw.response_to.is_none() {
                Outcome::Unknown
            } else {
                return Err(Code::Forbidden);
            };
            entries.insert(
                key,
                Entry {
                    command,
                    outcome,
                    origin: raw.origin,
                    intent: raw.intent,
                },
            );
        }
        // Before rename the staged document grants no authority. A runner
        // cannot have seen a command backed only by this temporary file.
        if staged {
            fs::unlinkat(&dir, STAGE, AtFlags::empty()).map_err(io)?;
            dir.sync_all().map_err(io)?;
        }
        Ok(Self {
            dir,
            entries,
            uncertain: false,
        })
    }

    pub fn check(&self) -> Result<()> {
        if self.uncertain {
            Err(Code::OutcomeUnknown)
        } else {
            Ok(())
        }
    }

    pub fn intent(&mut self, cmd: &Command, bytes: &[u8]) -> Result<()> {
        let key = (cmd.scope, cmd.lease.sandbox);
        if !self.entries.contains_key(&key) && self.entries.len() >= MAX_ENTRIES {
            return Err(Code::ResourceExhausted);
        }
        let origin = match cmd.action {
            Action::StartStored | Action::Resume { .. } => Some(bytes.to_vec()),
            _ => self
                .entries
                .get(&key)
                .filter(|e| e.command.lease == cmd.lease)
                .and_then(|e| e.origin.clone()),
        };
        let record = Record {
            version: if origin.is_some() { 2 } else { 1 },
            origin,
            intent: bytes.to_vec(),
            response_to: None,
            receipt: None,
        };
        self.publish(key, &record)?;
        self.entries.insert(
            key,
            Entry {
                command: *cmd,
                outcome: Outcome::Unknown,
                origin: record.origin,
                intent: record.intent,
            },
        );
        Ok(())
    }

    pub fn finish(
        &mut self,
        cmd: &Command,
        request: &[u8],
        bytes: &[u8],
        outcome: Outcome,
    ) -> Result<()> {
        let key = (cmd.scope, cmd.lease.sandbox);
        let entry = self.entries.get(&key).ok_or(Code::Internal)?;
        let record = Record {
            version: if entry.stored() { 2 } else { 1 },
            origin: entry.origin.clone(),
            intent: entry.intent.clone(),
            response_to: (entry.command != *cmd).then(|| request.to_vec()),
            receipt: Some(bytes.to_vec()),
        };
        self.publish(key, &record)?;
        self.entries.get_mut(&key).ok_or(Code::Internal)?.outcome = outcome;
        Ok(())
    }

    fn publish(&mut self, key: Key, record: &Record) -> Result<()> {
        self.check()?;
        let bytes = serde_json::to_vec(record).map_err(|_| Code::Internal)?;
        if bytes.len() as u64 > MAX_RECORD {
            return Err(Code::PayloadTooLarge);
        }
        // If any I/O fails, reopen to determine which command made it to disk.
        self.uncertain = true;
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
        fs::renameat(&self.dir, STAGE, &self.dir, name(key)).map_err(io)?;
        self.dir.sync_all().map_err(|_| Code::OutcomeUnknown)?;
        self.uncertain = false;
        Ok(())
    }
}
