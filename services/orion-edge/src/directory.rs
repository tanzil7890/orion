//! One signed record per regional sandbox. Never evict a live fence to make room.
use crate::{Binding, Update, Verifier};
use orion_crypto::route_token::MAX_TTL_MS;
use orion_domain::{SandboxId, Scope};
use orion_errors::{Code, Result};
use std::collections::HashMap;

type Key = (Scope, SandboxId);

struct Entry {
    signed: String,
    update: Update,
    retain_until: u64,
}

pub struct Directory {
    keys: Verifier,
    region: String,
    capacity: usize,
    entries: HashMap<Key, Entry>,
}

fn key(binding: &Binding) -> Key {
    (binding.scope, binding.lease.sandbox)
}

impl Directory {
    pub fn new(keys: Verifier, region: String, capacity: usize) -> Result<Self> {
        if !(1..=4096).contains(&capacity) || region.is_empty() || region.len() > 128 {
            return Err(Code::InvalidArgument);
        }
        Ok(Self {
            keys,
            region,
            capacity,
            entries: HashMap::new(),
        })
    }

    /// Every update is a complete, independently signed record. Miss replies
    /// take exactly the same path as pushed changes, including revocations.
    pub fn apply(&mut self, signed: String, now: u64) -> Result<()> {
        let update = self.keys.update(&signed, now)?;
        let b = &update.binding;
        if b.region != self.region {
            return Err(Code::Forbidden);
        }
        let id = key(b);
        if let Some(entry) = self.entries.get(&id) {
            let old = &entry.update;
            let prior = &old.binding;
            if b.revision < prior.revision
                || b.lease.generation < prior.lease.generation
                || b.lease.fence < prior.lease.fence
                || (b.lease.fence == prior.lease.fence && b.lease != prior.lease)
                || (b.revision == prior.revision
                    && (b != prior
                        || (old.revoked && !update.revoked)
                        || (!update.revoked && update.issued_ms < old.issued_ms)))
            {
                return Err(Code::StaleFence);
            }
            if entry.signed == signed {
                return Ok(());
            }
        } else if self.entries.len() >= self.capacity {
            // Even a short-lived entry guards against older still-valid tokens.
            self.entries.retain(|_, v| v.retain_until > now);
            if self.entries.len() >= self.capacity {
                return Err(Code::ResourceExhausted);
            }
        }
        self.entries.insert(
            id,
            Entry {
                signed,
                update,
                retain_until: now.saturating_add(MAX_TTL_MS),
            },
        );
        Ok(())
    }

    /// NotFound is the only result eligible for a bounded authoritative lookup.
    pub fn resolve(&self, binding: &Binding, now: u64) -> Result<u64> {
        let entry = self.entries.get(&key(binding)).ok_or(Code::NotFound)?;
        let prior = &entry.update;
        if binding.revision > prior.binding.revision {
            return Err(Code::NotFound);
        }
        if prior.binding != *binding {
            return Err(Code::StaleFence);
        }
        if prior.revoked {
            return Err(Code::Forbidden);
        }
        if now < prior.issued_ms || now >= prior.expires_ms {
            return Err(Code::NotFound);
        }
        Ok(prior.expires_ms)
    }

    pub(crate) fn signed(&self, binding: &Binding, now: u64) -> Result<String> {
        self.resolve(binding, now)?;
        Ok(self
            .entries
            .get(&key(binding))
            .ok_or(Code::NotFound)?
            .signed
            .clone())
    }
}
