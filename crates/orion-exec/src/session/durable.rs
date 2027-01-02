//! Crash recovery for terminal output, never restored execution authority.
//! Sync an intent before any dispatch and the new cursor before any response.
//! Unfinished work remains ambiguous. Only the node can validate a live grant.
mod storage;
use super::*;
use orion_crypto::DataKey;
use rustix::time::{ClockId, clock_gettime};
use serde::{Deserialize, Serialize};
use std::path::Path;
use storage::Storage;
use uuid::Uuid;
use zeroize::Zeroizing;

const REPLAY: Duration = Duration::from_secs(REPLAY_SECS);
const HISTORY: Duration = Duration::from_secs(HISTORY_SECS);

// An expired tombstone cannot make the same client ID eligible for reuse.
// Use the timestamp only for admission, never as evidence of a guest effect.
pub(super) fn fresh(id: RequestId) -> Result<()> {
    let name = id.to_string();
    let time = Uuid::parse_str(name.strip_prefix("req_").ok_or(Code::InvalidArgument)?)
        .ok()
        .and_then(|id| id.get_timestamp())
        .ok_or(Code::InvalidArgument)?;
    let (s, ns) = time.to_unix();
    let ms = s * 1000 + u64::from(ns / 1_000_000);
    let now = timestamp();
    if ms > now.saturating_add(1000) || ms.saturating_add(10_000) <= now {
        return Err(Code::PreconditionFailed);
    }
    Ok(())
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stamp {
    unix_ms: u64,
    tick_ms: u64,
}

impl Stamp {
    fn read() -> Result<Self> {
        #[cfg(target_os = "linux")]
        let clock = ClockId::Boottime;
        #[cfg(not(target_os = "linux"))]
        let clock = ClockId::Monotonic;
        let t = clock_gettime(clock);
        let unix_ms = timestamp();
        if unix_ms == 0 {
            return Err(Code::Unavailable);
        }
        Ok(Self {
            unix_ms,
            tick_ms: t.tv_sec as u64 * 1000 + t.tv_nsec as u64 / 1_000_000,
        })
    }

    fn elapsed(self, now: Self) -> Result<u64> {
        let ticks = now
            .tick_ms
            .checked_sub(self.tick_ms)
            .ok_or(Code::Unavailable)?;
        if now.unix_ms.saturating_add(100) < self.unix_ms.saturating_add(ticks) {
            return Err(Code::Unavailable);
        }
        Ok(ticks.max(now.unix_ms.saturating_sub(self.unix_ms)))
    }
}

// Neither a command body waiting for stdin nor an instruction to re-run an
// interrupted command is durable. Only the original start and terminal frames.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    owner: [u8; 32],
    start: Frame,
    next: u32,
    replay: Option<Replay>,
    remaining_ms: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Image {
    stamp: Stamp,
    seen: HashMap<RequestId, u64>,
    records: Vec<Record>,
}

fn remaining(until: Instant, now: Instant) -> u64 {
    until.saturating_duration_since(now).as_millis() as u64
}

impl Image {
    fn capture(table: &Table, now: Instant, stamp: Stamp) -> Self {
        let seen = table
            .seen
            .iter()
            .filter_map(|(&id, &until)| {
                let ms = remaining(until, now);
                (ms > 0).then_some((id, ms))
            })
            .collect();
        let records = table
            .sessions
            .iter()
            .filter_map(|(&exec_id, s)| {
                let remaining_ms = remaining(s.deadline + REPLAY, now);
                (remaining_ms > 0).then(|| Record {
                    owner: s.owner,
                    start: Frame {
                        version: 1,
                        exec_id,
                        resume_token: s.token.clone(),
                        sequence: 1,
                        ack_sequence: 0,
                        event: s.start.clone(),
                    },
                    next: s.next,
                    replay: matches!(s.phase, Phase::Done).then(|| s.replay.clone()),
                    remaining_ms,
                })
            })
            .collect();
        Self {
            stamp,
            seen,
            records,
        }
    }

    fn restore(self, now: Instant) -> Result<Table> {
        let elapsed = self.stamp.elapsed(Stamp::read()?)?;
        let mut table = Table::default();
        if self.seen.len() > MAX_HISTORY || self.records.len() > MAX_SESSIONS {
            return Err(Code::ResourceExhausted);
        }
        for (id, ms) in self.seen {
            if ms > HISTORY.as_millis() as u64 {
                return Err(Code::Forbidden);
            }
            if ms > elapsed {
                table
                    .seen
                    .insert(id, now + Duration::from_millis(ms - elapsed));
            }
        }
        for record in self.records {
            if record.remaining_ms <= elapsed {
                continue;
            }
            record.start.validate()?;
            let id = record.start.exec_id;
            let Input::Start {
                limit, timeout_ms, ..
            } = record.start.event
            else {
                return Err(Code::Forbidden);
            };
            if !table.seen.contains_key(&id)
                || table.sessions.contains_key(&id)
                || !(2..=MAX_INPUT_SEQUENCE + 1).contains(&record.next)
                || record.remaining_ms > REPLAY.as_millis() as u64 + timeout_ms
            {
                return Err(Code::Forbidden);
            }
            let until = now + Duration::from_millis(record.remaining_ms - elapsed);
            let (phase, replay) = match record.replay {
                Some(terminal) => (Phase::Done, terminal),
                None => (Phase::Interrupted, Replay::new(0)),
            };
            table.sessions.insert(
                id,
                Session {
                    instance: Arc::new(()),
                    owner: record.owner,
                    token: record.start.resume_token,
                    start: record.start.event,
                    next: record.next,
                    last: None,
                    phase,
                    started: now,
                    started_ms: self.stamp.unix_ms,
                    deadline: until.checked_sub(REPLAY).ok_or(Code::Unavailable)?,
                    limit,
                    replay,
                },
            );
        }
        Ok(table)
    }
}

pub(super) struct Journal {
    // A run or cancel callback can outlive its terminal or pruned session.
    // Each holds a clone while outside the table lock.
    pub(super) callbacks: Arc<()>,
    store: Storage,
    key: DataKey,
    anchor: (Stamp, Instant),
    failed: bool,
}

impl Journal {
    fn load(&self) -> Result<Table> {
        let bytes = self
            .key
            .open(self.store.load()?, self.store.aad()?.as_bytes())
            .map_err(|_| Code::Forbidden)?;
        let image: Image = serde_json::from_slice(&bytes).map_err(|_| Code::Forbidden)?;
        image.restore(Instant::now())
    }

    fn check(&self, now: Instant) -> Result<Stamp> {
        if self.failed {
            return Err(Code::OutcomeUnknown);
        }
        let stamp = Stamp::read()?;
        // A suspended process may retain Instant deadlines beyond their real
        // lifetime. Require reopen and charge the entire gap before replay.
        if self.anchor.0.elapsed(stamp)? > remaining(now, self.anchor.1).saturating_add(100) {
            return Err(Code::Unavailable);
        }
        Ok(stamp)
    }
}

impl Table {
    pub(super) fn prepare(&mut self, now: Instant) -> Result<()> {
        if let Some(journal) = &self.journal {
            journal.check(now)?;
            let before = (self.sessions.len(), self.seen.len());
            self.sessions.retain(|_, s| s.retained(now));
            self.seen.retain(|_, until| now < *until);
            if before != (self.sessions.len(), self.seen.len()) {
                self.persist()?;
            }
        }
        Ok(())
    }

    pub(super) fn persist_reply(&mut self, id: RequestId) -> Result<()> {
        // The command or acknowledgment may already have taken effect.
        // Never give a caller a retryable admission error after that point.
        self.persist().map_err(|_| Code::OutcomeUnknown)?;
        if self.journal.is_some()
            && !self
                .sessions
                .get(&id)
                .is_some_and(|s| s.retained(Instant::now()))
        {
            return Err(Code::OutcomeUnknown);
        }
        Ok(())
    }

    // Failure after a state transition poisons every channel until clean
    // recovery. A reply can never be read from uncommitted in-memory state.
    pub(super) fn persist(&mut self) -> Result<()> {
        if self.journal.is_none() {
            return Ok(());
        }
        let outcome = self.publish();
        if outcome.is_err()
            && let Some(journal) = &mut self.journal
        {
            journal.failed = true;
        }
        outcome
    }

    fn publish(&mut self) -> Result<()> {
        let now = Instant::now();
        let stamp = self.journal.as_ref().ok_or(Code::Internal)?.check(now)?;
        let image = Image::capture(self, Instant::now(), stamp);
        let journal = self.journal.as_mut().ok_or(Code::Internal)?;
        let raw = serde_json::to_vec(&image).map_err(|_| Code::Internal)?;
        let encrypted = journal.key.seal(raw, journal.store.aad()?.as_bytes())?;
        journal.store.publish(encrypted)?;
        journal.check(Instant::now())?;
        Ok(())
    }
}

impl Sessions {
    /// Provision once in a new private directory, with a fresh dedicated key.
    /// Never initialize over a failed journal. Keep this key outside the tree.
    pub fn initialize(root: &Path, key: [u8; 32]) -> Result<Self> {
        Self::open_journal(root, key, true)
    }

    /// Reopen only after verifying the trusted clock, storage and key source.
    /// Existing callers still authenticate every frame and its exact worker.
    pub fn recover(root: &Path, key: [u8; 32]) -> Result<Self> {
        Self::open_journal(root, key, false)
    }

    fn open_journal(root: &Path, key: [u8; 32], create: bool) -> Result<Self> {
        let journal = Journal {
            callbacks: Arc::new(()),
            key: DataKey::from_provider(Zeroizing::new(key))?,
            store: Storage::open(root, create)?,
            anchor: (Stamp::read()?, Instant::now()),
            failed: false,
        };
        let mut table = if create {
            Table::default()
        } else {
            journal.load()?
        };
        table.journal = Some(journal);
        table.persist()?;
        Ok(Self(Mutex::new(table)))
    }

    /// Discard the in-memory table and recover its authenticated image while
    /// retaining the exclusive directory lock. Only a quiescent registry may
    /// be reloaded. The controller must not recreate a worker from this data.
    pub fn reload(&self) -> Result<()> {
        let mut table = self.0.lock().map_err(|_| Code::Unavailable)?;
        table.prepare(Instant::now())?;
        if table
            .sessions
            .values()
            .any(|s| !matches!(s.phase, Phase::Interrupted | Phase::Done))
        {
            return Err(Code::Conflict);
        }
        let journal = table.journal.as_mut().ok_or(Code::UnsupportedCapability)?;
        if Arc::strong_count(&journal.callbacks) != 1 {
            return Err(Code::Conflict);
        }
        journal.check(Instant::now())?;
        journal.failed = true;
        let mut next = journal.load()?;
        journal.failed = false;
        next.journal = table.journal.take();
        *table = next;
        table.persist()
    }

    /// Drop expired records during idle periods, in addition to admission
    /// and restart cleanup. Never renew the replay or tombstone window.
    pub fn sweep(&self) -> Result<()> {
        let mut table = self.0.lock().map_err(|_| Code::Unavailable)?;
        table.prepare(Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rollback_never_extends_a_saved_window() {
        let saved = Stamp {
            unix_ms: 10_000,
            tick_ms: 2_000,
        };
        let elapsed = |unix_ms, tick_ms| saved.elapsed(Stamp { unix_ms, tick_ms });
        assert_eq!(elapsed(10_100, 2_200), Ok(200));
        assert_eq!(elapsed(10_099, 2_200), Err(Code::Unavailable));
        assert_eq!(elapsed(12_000, 1_999), Err(Code::Unavailable));
        assert_eq!(elapsed(21_000, 2_001), Ok(11_000));
    }
}
