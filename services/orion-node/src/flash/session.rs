//! Serialized requests per guest. Cancellation never waits for the call lock.
use super::*;
use orion_protocol::{Channel, read_frame, write_frame};
use std::time::Duration;
use std::{
    collections::HashSet,
    net::Shutdown,
    os::unix::net::UnixStream,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

#[derive(Default)]
struct History {
    seen: HashSet<RequestId>,
    next: u64,
}
pub struct Session {
    pub issuer: Option<Arc<orion_policy::Issuer>>,
    pub lease: Lease,
    assignment: Option<[u8; 32]>,
    expires: AtomicU64,
    stream: UnixStream,
    retired: AtomicBool,
    active: Mutex<Option<RequestId>>,
    history: Mutex<History>,
}
impl Session {
    pub fn new(stream: UnixStream, lease: Lease) -> Self {
        Self {
            stream,
            issuer: None,
            lease,
            assignment: None,
            expires: AtomicU64::new(boot_ms() + LEASE_MS),
            retired: AtomicBool::new(false),
            active: Mutex::new(None),
            history: Mutex::new(History::default()),
        }
    }
    #[cfg(feature = "dev-reconcile")]
    pub fn managed(
        stream: UnixStream,
        lease: Lease,
        assignment: [u8; 32],
        expires: u64,
        issuer: Arc<orion_policy::Issuer>,
    ) -> Self {
        Self {
            issuer: Some(issuer),
            assignment: Some(assignment),
            expires: AtomicU64::new(expires),
            ..Self::new(stream, lease)
        }
    }
    pub fn expires(&self) -> u64 {
        self.expires.load(Ordering::Acquire)
    }
    pub fn alive(&self) -> bool {
        !self.retired.load(Ordering::Acquire)
            && boot_ms() < self.expires()
            && self
                .active
                .lock()
                .is_ok_and(|id| id.is_some() || idle(&self.stream))
    }
    pub fn retire(&self) {
        self.retired.store(true, Ordering::Release);
        let _ = self.stream.shutdown(Shutdown::Both);
    }
    pub fn cancel(&self, id: RequestId) -> Result<()> {
        let current = self.active.lock().map_err(|_| Code::Unavailable)?;
        if *current != Some(id) {
            return Err(Code::NotFound);
        }
        self.retired.store(true, Ordering::Release);
        self.stream
            .shutdown(Shutdown::Write)
            .map_err(|_| Code::OutcomeUnknown)
    }
    pub fn send(&self, id: RequestId, action: Action, timeout: u64) -> Result<Streams> {
        let mut h = self.history.try_lock().map_err(|_| Code::Conflict)?;
        if !self.alive() {
            return Err(Code::Unavailable);
        }
        if h.seen.contains(&id) {
            return Err(Code::IdempotencyKeyReused);
        }
        if h.next > MAX_CALLS && !matches!(action, Action::Terminate) {
            return Err(Code::ResourceExhausted);
        }
        action.validate()?;
        if !(10..=3000).contains(&timeout) {
            return Err(Code::InvalidArgument);
        }
        let now = boot_ms();
        let expires = self.expires();
        if now + timeout > expires {
            return Err(Code::DeadlineExceeded);
        }
        let mut cmd = Command {
            proof: None,
            lease: self.lease,
            assignment: self.assignment,
            expires,
            deadline: now + timeout,
            sequence: h.next,
            id,
            action,
        };
        if let Some(authority) = &self.issuer {
            authority.bind(&mut cmd, now)?
        } else if self.assignment.is_some()
            || cmd.action.grant().is_some()
            || matches!(
                cmd.action,
                Action::Discard | Action::Inspect | Action::Renew { .. }
            )
        {
            return Err(Code::UnsupportedCapability);
        }
        if serde_json::to_vec(&cmd)
            .map_err(|_| Code::InvalidArgument)?
            .len()
            > orion_protocol::MAX_FRAME
        {
            return Err(Code::PayloadTooLarge);
        }
        let stream = self.stream.try_clone().map_err(|_| Code::Unavailable)?;
        let mut channel = Channel::new(
            stream,
            Instant::now() + Duration::from_millis(timeout + 200),
        );
        h.seen.insert(id);
        h.next += 1;
        let mut current = self.active.lock().map_err(|_| Code::Unavailable)?;
        if write_frame(&mut channel, &cmd).is_err() {
            self.retire();
            return Err(Code::OutcomeUnknown);
        }
        *current = Some(id);
        drop(current);
        let response = read_frame::<Reply>(&mut channel);
        let mut current = self.active.lock().map_err(|_| Code::Unavailable)?;
        *current = None;
        let mut result = response
            .map_err(|_| Code::OutcomeUnknown)
            .and_then(|reply| reply.verify(&cmd));
        if (self.retired.load(Ordering::Acquire)
            || (self.assignment.is_some() && boot_ms() >= cmd.deadline))
            && result.is_ok()
        {
            result = Err(Code::OutcomeUnknown)
        }
        if let Action::Renew { until } = cmd.action
            && result.is_ok()
        {
            // The call lock still protects this stream. An ambiguous reply
            // cannot authorize the next command using the longer deadline.
            self.expires.store(until, Ordering::Release);
        }
        if !cmd.reusable(&result) || matches!(cmd.action, Action::Terminate) {
            self.retire()
        }
        result
    }
}
