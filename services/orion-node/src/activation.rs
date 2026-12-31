//! Single-owner activation admission. No runner access from untrusted frames.
//! The Linux process journal independently guards slot and process identity.
mod journal;
#[cfg(test)]
mod tests;

use journal::Journal;
use orion_domain::{RequestId, Scope};
use orion_errors::{Code, Result};
use orion_placement::{Lease, Node, Resources};
use orion_protocol::activation::{Action, Command, Offer, Outcome, Receipt, Signer, verify};
use orion_runtime_api::FLASH_SLOT_LIMITS;
use rustix::time::{ClockId, clock_gettime};
use std::{path::Path, time::Duration};

const MAX_BUDGET_MS: u64 = 15_000;
const SAFETY_MS: u64 = 1_000;
const MAX_ROUND_TRIP_MS: u64 = 2_000;
// The controller accepts a receipt for up to three seconds.
const READY_MARGIN: Duration = Duration::from_secs(4);

/// Absolute, local and valid only within the current boot. A runner must
/// independently quiesce on expiry even when the agent is stopped or killed.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
pub struct Deadline(u64);

impl Deadline {
    pub fn local_millis() -> u64 {
        #[cfg(target_os = "linux")]
        let clock = ClockId::Boottime;
        #[cfg(not(target_os = "linux"))]
        let clock = ClockId::Monotonic;
        let t = clock_gettime(clock);
        t.tv_sec as u64 * 1000 + t.tv_nsec as u64 / 1_000_000
    }

    pub fn as_millis(self) -> u64 {
        self.0
    }

    /// Read back a deadline from an authenticated same-boot runner only.
    /// Neither the remote peer nor the on-disk journal supplies this value.
    pub fn from_local_millis(ms: u64) -> Result<Self> {
        let left = ms.saturating_sub(Self::local_millis());
        if !(1..=MAX_BUDGET_MS - SAFETY_MS).contains(&left) {
            return Err(Code::DeadlineExceeded);
        }
        Ok(Self(ms))
    }

    fn issue(sent: u64, budget: u64) -> Result<Self> {
        let elapsed = Self::local_millis().checked_sub(sent);
        if elapsed.is_none_or(|ms| ms > MAX_ROUND_TRIP_MS)
            || !(SAFETY_MS + 1..=MAX_BUDGET_MS).contains(&budget)
        {
            return Err(Code::DeadlineExceeded);
        }
        // Charge the entire round trip, including controller locks and commit.
        Self::from_local_millis(
            sent.checked_add(budget - SAFETY_MS)
                .ok_or(Code::DeadlineExceeded)?,
        )
    }

    pub fn remaining(self) -> Duration {
        Duration::from_millis(self.0.saturating_sub(Self::local_millis()))
    }

    pub fn expired(self) -> bool {
        self.remaining().is_zero()
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Status {
    Ready(Deadline),
    /// Confirmed absence of the exact activation and all its writers.
    Stopped,
    Unknown,
}

/// Trusted, bounded local authority. Every method must check the full
/// assignment and bind its effects to that exact identity. An implementation
/// must enforce the absolute stop deadline independently of the agent, and
/// atomically refuse a renewal that crosses the previous deadline. Never
/// infer Stopped from transport failure or an empty in-memory directory.
pub trait Runner {
    fn start(&mut self, command: &Command, deadline: Deadline) -> Result<Status>;
    fn inspect(&mut self, command: &Command) -> Result<Status>;
    fn renew(&mut self, command: &Command, deadline: Deadline) -> Result<Status>;
    /// Withdraw only the exact assignment. An unsupported or interrupted
    /// stop retains authority until inspection proves quiescence or expiry.
    fn stop(&mut self, _command: &Command) -> Result<Status> {
        Err(Code::UnsupportedCapability)
    }
}

#[derive(PartialEq, Eq)]
enum History {
    New,
    // A previously unknown command was inspected before any Start.
    InspectionOnly,
    Started,
    Stopping,
    Stopped,
}

struct Challenge {
    id: RequestId,
    sent: u64,
    binding: (Scope, Lease),
}

pub struct Agent<R> {
    node: Node,
    control: [u8; 32],
    key: Signer,
    runner: R,
    tested_until: Option<Deadline>,
    pending: Option<Challenge>,
    journal: Journal,
}

fn validate_lease(node: &Node, l: Lease) -> Result<()> {
    let r = l.resources;
    if node.id != l.node {
        return Err(Code::Forbidden);
    }
    r.validate()?;
    if l.id.get_version_num() != 4
        || l.id.as_bytes()[8] & 0xc0 != 0x80
        || r.slots != 1
        || (r.cpu_millis, r.memory_mib) != FLASH_SLOT_LIMITS
        || !node.capacity.fits(r)
    {
        return Err(Code::InvalidArgument);
    }
    Ok(())
}

fn validate(node: &Node, cmd: &Command) -> Result<()> {
    if cmd.ticket == cmd.challenge || node.template_digest != cmd.digest {
        return Err(Code::Forbidden);
    }
    validate_lease(node, cmd.lease)
}

impl<R: Runner> Agent<R> {
    /// The operator supplies a trusted private directory dedicated to this node.
    pub fn open(
        root: &Path,
        node: Node,
        control: [u8; 32],
        key: Signer,
        runner: R,
    ) -> Result<Self> {
        node.validate()?;
        if !node.kvm || control == key.public() || control == [0; 32] {
            return Err(Code::Forbidden);
        }
        let journal = Journal::open(root, &node, control, key.public())?;
        Ok(Self {
            node,
            control,
            key,
            runner,
            tested_until: None,
            pending: None,
            journal,
        })
    }

    /// Issuing another challenge invalidates all earlier replies, including
    /// delayed Start commands. Pending challenges never survive a restart.
    pub fn offer(&mut self, scope: Scope, lease: Lease, request: RequestId) -> Result<Vec<u8>> {
        self.journal.check()?;
        validate_lease(&self.node, lease)?;
        let challenge = RequestId::generate();
        self.pending = Some(Challenge {
            id: challenge,
            sent: Deadline::local_millis(),
            binding: (scope, lease),
        });
        self.key.sign(&Offer {
            scope,
            lease,
            challenge,
            request,
        })
    }

    /// Fail closed on every restart until this node passes a fresh local test.
    pub fn report(
        &mut self,
        challenge: RequestId,
        self_test: impl FnOnce(&Node) -> bool,
    ) -> Result<Vec<u8>> {
        let tested_at = Deadline::local_millis();
        let was_healthy = self.healthy();
        self.tested_until = None;
        let pending = self.pending.take();
        self.journal.check()?;
        let (report, healthy) =
            crate::heartbeat::report(&self.key, &self.node, challenge, self_test)?;
        if healthy {
            if was_healthy {
                self.pending = pending;
            }
            self.tested_until = Some(Deadline(
                tested_at
                    .checked_add(MAX_BUDGET_MS)
                    .ok_or(Code::DeadlineExceeded)?,
            ));
        }
        Ok(report)
    }

    fn healthy(&self) -> bool {
        self.tested_until.is_some_and(|until| !until.expired())
    }

    pub fn apply(&mut self, bytes: &[u8]) -> Result<Vec<u8>> {
        let cmd = verify::<Command>(self.control, bytes)?;
        let pending = self.pending.as_ref().ok_or(Code::StaleFence)?;
        if pending.id != cmd.challenge || pending.binding != (cmd.scope, cmd.lease) {
            return Err(Code::StaleFence);
        }
        let sent = pending.sent;
        self.pending = None;
        let deadline = Deadline::issue(sent, cmd.budget_ms)?;
        validate(&self.node, &cmd)?;
        if matches!(cmd.action, Action::Start | Action::Renew)
            && (!self.healthy() || (self.node.draining && cmd.action == Action::Start))
        {
            return Err(Code::Unavailable);
        }
        let existing = self.authority(&cmd)?;
        let status = match cmd.action {
            Action::Start => {
                if existing != History::New {
                    return Err(Code::StaleFence);
                }
                self.admit(cmd.lease.resources, deadline)?;
                self.intent(&cmd, bytes, deadline)?;
                self.runner.start(&cmd, deadline).unwrap_or(Status::Unknown)
            }
            Action::Renew => {
                if existing != History::Started {
                    return Err(Code::StaleFence);
                }
                match self.runner.inspect(&cmd).unwrap_or(Status::Unknown) {
                    Status::Ready(prior) if prior.expired() => return Err(Code::DeadlineExceeded),
                    Status::Ready(prior) => {
                        self.intent(&cmd, bytes, deadline)?;
                        if prior.expired() {
                            return Err(Code::DeadlineExceeded);
                        }
                        self.runner.renew(&cmd, deadline).unwrap_or(Status::Unknown)
                    }
                    other => other,
                }
            }
            Action::Stop => {
                if existing != History::Started {
                    return Err(Code::StaleFence);
                }
                // A crash here must never restore the ability to renew.
                // Only inspection can resolve an interrupted withdrawal.
                self.journal.intent(&cmd, bytes)?;
                if deadline.expired() {
                    return Err(Code::DeadlineExceeded);
                }
                match self.runner.stop(&cmd) {
                    Ok(Status::Stopped) => Status::Stopped,
                    _ => Status::Unknown,
                }
            }
            Action::Inspect => {
                // Persist even an absent assignment as a tombstone before
                // acknowledging it. A delayed Start can never follow this read.
                if existing == History::New {
                    self.journal.intent(&cmd, bytes)?;
                }
                match existing {
                    History::Stopped => Status::Stopped,
                    _ => match self.runner.inspect(&cmd).unwrap_or(Status::Unknown) {
                        Status::Ready(_) if existing != History::Started => Status::Unknown,
                        other => other,
                    },
                }
            }
        };
        let outcome = match status {
            Status::Ready(stop)
                if self.healthy()
                    && deadline.remaining() > READY_MARGIN
                    && stop.remaining() > READY_MARGIN
                    && (cmd.action == Action::Inspect || stop <= deadline) =>
            {
                Outcome::Ready
            }
            Status::Stopped => Outcome::Stopped,
            _ => Outcome::Unknown,
        };
        let response = self.key.sign(&Receipt {
            command: cmd,
            outcome,
        })?;
        self.journal.finish(&cmd, bytes, &response, outcome)?;
        // A slow fsync may have consumed the entire response window.
        if deadline.expired()
            || (outcome == Outcome::Ready
                && (!self.healthy()
                    || deadline.remaining() <= READY_MARGIN
                    || matches!(status, Status::Ready(d) if d.remaining() <= READY_MARGIN)))
        {
            return Err(Code::DeadlineExceeded);
        }
        Ok(response)
    }

    fn intent(&mut self, cmd: &Command, bytes: &[u8], deadline: Deadline) -> Result<()> {
        if deadline.remaining() <= READY_MARGIN {
            return Err(Code::DeadlineExceeded);
        }
        self.journal.intent(cmd, bytes)?;
        if !self.healthy() || deadline.remaining() <= READY_MARGIN {
            return Err(Code::DeadlineExceeded);
        }
        Ok(())
    }

    /// Preserve the high-water fence across node restart and failed effects.
    fn authority(&mut self, cmd: &Command) -> Result<History> {
        self.journal.check()?;
        let Some(entry) = self
            .journal
            .entries
            .get_mut(&(cmd.scope, cmd.lease.sandbox))
        else {
            return Ok(History::New);
        };
        let old = entry.command.lease;
        if old == cmd.lease {
            return Ok(if entry.stopped {
                History::Stopped
            } else if entry.command.action == Action::Inspect {
                History::InspectionOnly
            } else if entry.command.action == Action::Stop {
                History::Stopping
            } else {
                History::Started
            });
        }
        if old.fence >= cmd.lease.fence
            || old.generation > cmd.lease.generation
            || old.id == cmd.lease.id
        {
            return Err(Code::StaleFence);
        }
        if !entry.stopped {
            if self.runner.inspect(&entry.command) != Ok(Status::Stopped) {
                return Err(Code::Conflict);
            }
            entry.stopped = true;
        }
        Ok(History::New)
    }

    /// Charge uncertain assignments in full. Only a positive inspection of
    /// termination can free a slot, including after reboot or loss of contact.
    fn admit(&mut self, demand: Resources, deadline: Deadline) -> Result<()> {
        // When there is already room, no external probe is necessary.
        let total = self
            .journal
            .entries
            .values()
            .filter(|e| !e.stopped)
            .try_fold(demand, |used, e| {
                used.checked_add(e.command.lease.resources)
            });
        if total.is_some_and(|r| self.node.capacity.fits(r)) {
            return Ok(());
        }
        let mut used = demand;
        for entry in self.journal.entries.values_mut().filter(|e| !e.stopped) {
            if deadline.remaining() <= READY_MARGIN {
                return Err(Code::DeadlineExceeded);
            }
            if self.runner.inspect(&entry.command) == Ok(Status::Stopped) {
                entry.stopped = true;
                continue;
            }
            used = used
                .checked_add(entry.command.lease.resources)
                .ok_or(Code::ResourceExhausted)?;
            if !self.node.capacity.fits(used) {
                return Err(Code::ResourceExhausted);
            }
        }
        Ok(())
    }
}

impl<R: Runner> Agent<R> {
    /// Handle one signed heartbeat or activation on a private stream. The
    /// caller owns socket admission, peer authentication and the deadline.
    pub fn serve_once(
        &mut self,
        mut channel: orion_protocol::Channel,
        self_test: impl FnOnce(&Node) -> bool,
    ) -> Result<()> {
        use orion_protocol::activation::{Request, receive, send};
        let request = verify::<Request>(self.control, &receive(&mut channel)?)?;
        match request {
            Request::Heartbeat { node, challenge } => {
                if node != self.node.id {
                    return Err(Code::Forbidden);
                }
                send(&mut channel, &self.report(challenge, self_test)?)
            }
            Request::Offer {
                scope,
                lease,
                request,
            } => {
                let offer = self.offer(scope, lease, request)?;
                let result = (|| {
                    send(&mut channel, &offer)?;
                    let command = receive(&mut channel)?;
                    send(&mut channel, &self.apply(&command)?)
                })();
                self.pending = None;
                result
            }
        }
    }
}
