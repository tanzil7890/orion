use crate::{Cas, exclusive, io};
use orion_artifacts::{Digest, MAX_BLOB};
use orion_errors::{Code, Result};
use rustix::fs;
use std::{collections::BTreeSet, time::SystemTime};

#[derive(Default, Debug, Clone, Copy, Eq, PartialEq)]
pub struct Usage {
    pub bytes: u64,
    pub objects: u32,
    pub quarantined_bytes: u64,
    pub quarantined_objects: u32,
    /// Full sizes reserved, including the parts still in transit.
    pub staged_bytes: u64,
    pub staged_objects: u32,
}

pub(super) struct Entry {
    pub digest: Digest,
    bytes: u64,
    last_used: SystemTime,
}

#[derive(Default)]
pub(super) struct Inventory {
    pub usage: Usage,
    pub live: Vec<Entry>,
    quarantine: Vec<String>,
}

fn add(total: &mut u64, n: u64) -> Result<()> {
    *total = total.checked_add(n).ok_or(Code::ResourceExhausted)?;
    Ok(())
}

fn generated(s: &str) -> Result<&str> {
    let (prefix, suffix) = s.rsplit_once('-').ok_or(Code::Forbidden)?;
    if suffix.len() != 32 || !suffix.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Code::Forbidden);
    }
    Ok(prefix)
}

impl Cas {
    // The directory is the durable index. Only mutate after finishing the
    // directory scan. In particular, never infer a dead upload from its age.
    pub(super) fn inventory(&self) -> Result<Inventory> {
        let mut names = Vec::new();
        for entry in fs::Dir::read_from(&self.dir).map_err(io)? {
            let entry = entry.map_err(io)?;
            let name = entry.file_name().to_str().map_err(|_| Code::Forbidden)?;
            if !matches!(name, "." | "..") {
                if names.len() >= 8192 {
                    return Err(Code::ResourceExhausted);
                }
                names.push(name.to_owned());
            }
        }
        let mut state = Inventory::default();
        let usage = &mut state.usage;
        for name in names {
            let file = self.file(&name)?;
            let meta = file.metadata().map_err(io)?;
            if let Some(rest) = name.strip_prefix(".stage-") {
                let size = generated(rest)?
                    .parse::<u64>()
                    .map_err(|_| Code::Forbidden)?;
                if !(1..=MAX_BLOB).contains(&size) || meta.len() > size {
                    return Err(Code::Forbidden);
                }
                if exclusive(&file)? {
                    self.remove(&name)?;
                } else {
                    usage.staged_objects += 1;
                    add(&mut usage.staged_bytes, size)?;
                }
            } else if let Some(rest) = name.strip_prefix(".bad-") {
                generated(rest)?
                    .parse::<Digest>()
                    .map_err(|_| Code::Forbidden)?;
                usage.quarantined_objects += 1;
                add(&mut usage.quarantined_bytes, meta.len())?;
                state.quarantine.push(name);
            } else {
                state.live.push(Entry {
                    digest: name.parse().map_err(|_| Code::Forbidden)?,
                    bytes: meta.len(),
                    last_used: meta.modified().map_err(io)?,
                });
                usage.objects += 1;
                add(&mut usage.bytes, meta.len())?;
            }
        }
        Ok(state)
    }

    pub fn usage(&self) -> Result<Usage> {
        let _guard = self.transaction()?;
        Ok(self.inventory()?.usage)
    }

    /// Explicit administrative action. Normal eviction preserves evidence.
    pub fn purge_quarantine(&self) -> Result<Usage> {
        let _guard = self.transaction()?;
        for name in self.inventory()?.quarantine {
            if exclusive(&self.file(&name)?)? {
                self.remove(&name)?;
            }
        }
        Ok(self.inventory()?.usage)
    }

    /// Best effort by last successful access. Live pins take precedence.
    pub fn evict_to(&self, target_bytes: u64) -> Result<Usage> {
        let _guard = self.transaction()?;
        self.sweep(
            self.inventory()?,
            target_bytes,
            u32::MAX,
            &BTreeSet::new(),
            false,
        )
    }

    /// Sweep unmarked, unpinned objects in this partition only. The caller
    /// provides all retained manifest and chunk digests, including descendants.
    pub fn collect(&self, marked: &BTreeSet<Digest>) -> Result<Usage> {
        let _guard = self.transaction()?;
        self.sweep(self.inventory()?, 0, 0, marked, false)
    }

    pub(super) fn make_room(&self, incoming: u64) -> Result<()> {
        let state = self.inventory()?;
        let bytes = self
            .limits
            .max_bytes
            .checked_sub(incoming)
            .and_then(|n| n.checked_sub(state.usage.quarantined_bytes))
            .ok_or(Code::ResourceExhausted)?;
        let objects = (self.limits.max_objects - 1)
            .checked_sub(state.usage.quarantined_objects)
            .ok_or(Code::ResourceExhausted)?;
        if state.usage.bytes <= bytes && state.usage.objects <= objects {
            return Ok(());
        }
        if !self.auto_evict {
            return Err(Code::ResourceExhausted);
        }
        self.sweep(state, bytes, objects, &BTreeSet::new(), true)?;
        Ok(())
    }

    fn sweep(
        &self,
        mut state: Inventory,
        bytes: u64,
        objects: u32,
        marked: &BTreeSet<Digest>,
        require_fit: bool,
    ) -> Result<Usage> {
        let mut victims = Vec::new();
        let mut usage = state.usage;
        state.live.sort_unstable_by_key(|e| (e.last_used, e.digest));
        for entry in state.live {
            if usage.bytes <= bytes && usage.objects <= objects {
                break;
            }
            if marked.contains(&entry.digest) {
                continue;
            }
            let name = entry.digest.to_string();
            let file = self.file(&name)?;
            if exclusive(&file)? {
                victims.push(name);
                usage.bytes -= entry.bytes;
                usage.objects -= 1;
            }
        }
        if require_fit && (usage.bytes > bytes || usage.objects > objects) {
            return Err(Code::ResourceExhausted);
        }
        // No new pins can start between selection and removal. The same
        // partition transaction covers both, even across separate processes.
        for name in victims {
            self.remove(&name)?;
        }
        Ok(usage)
    }
}
