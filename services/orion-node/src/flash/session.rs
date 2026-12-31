//! Serialized requests per guest. Cancellation never waits for the call lock.
use super::*;
use orion_protocol::{Channel, read_frame, write_frame};
use std::sync::Condvar;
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
struct Gate {
    // The one caller holding the history owns the wire until it receives
    // the reply. No mutex is held over that I/O.
    history: Option<History>,
    closing: bool,
}
pub struct Session {
    pub issuer: Option<Arc<orion_policy::Issuer>>,
    pub lease: Lease,
    assignment: Option<[u8; 32]>,
    expires: AtomicU64,
    stream: UnixStream,
    retired: AtomicBool,
    active: Mutex<Option<RequestId>>,
    gate: Mutex<Gate>,
    drained: Condvar,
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
            gate: Mutex::new(Gate {
                history: Some(History::default()),
                closing: false,
            }),
            drained: Condvar::new(),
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
        if !(10..=3000).contains(&timeout) {
            return Err(Code::InvalidArgument);
        }
        let deadline = boot_ms() + timeout;
        let mut gate = self.gate.lock().map_err(|_| Code::Unavailable)?;
        if gate.closing {
            return Err(Code::Unavailable);
        }
        if self.assignment.is_some()
            && matches!(action, Action::Terminate | Action::HibernateStored)
        {
            // Exclude even a caller that cloned the session before withdrawal.
            // Drain the one prior call inside this command's original budget.
            gate.closing = true;
            while gate.history.is_none() {
                let left = deadline.min(self.expires()).saturating_sub(boot_ms());
                if left < 10 {
                    self.retire();
                    return Err(Code::DeadlineExceeded);
                }
                gate = self
                    .drained
                    .wait_timeout(gate, Duration::from_millis(left))
                    .map_err(|_| Code::Unavailable)?
                    .0;
            }
        }
        let mut history = gate.history.take().ok_or(Code::Conflict)?;
        drop(gate);
        let result = self.exchange(id, action, deadline, &mut history);
        let mut gate = self.gate.lock().map_err(|_| Code::Unavailable)?;
        gate.history = Some(history);
        if gate.closing {
            self.drained.notify_one();
        }
        result
    }
    fn exchange(
        &self,
        id: RequestId,
        action: Action,
        deadline: u64,
        h: &mut History,
    ) -> Result<Streams> {
        if !self.alive() {
            return Err(Code::Unavailable);
        }
        if h.seen.contains(&id) {
            return Err(Code::IdempotencyKeyReused);
        }
        if !action.permits_sequence(h.next) {
            return Err(Code::ResourceExhausted);
        }
        action.validate()?;
        let now = boot_ms();
        let expires = self.expires();
        let timeout = deadline.saturating_sub(now);
        if deadline > expires || timeout == 0 {
            return Err(Code::DeadlineExceeded);
        }
        let mut cmd = Command {
            proof: None,
            lease: self.lease,
            assignment: self.assignment,
            expires,
            deadline,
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
            // The call still owns this stream. An ambiguous reply
            // cannot authorize the next command using the longer deadline.
            self.expires.store(until, Ordering::Release);
        }
        if !cmd.reusable(&result)
            || matches!(cmd.action, Action::Terminate | Action::HibernateStored)
        {
            self.retire()
        }
        result
    }
}

#[cfg(all(test, feature = "dev-reconcile"))]
mod tests {
    use super::*;
    use orion_domain::{Fence, Generation, OrganizationId, ProjectId};
    use std::io::Read;

    fn pair() -> (Arc<Session>, UnixStream) {
        let lease = Lease {
            scope: Scope {
                org: OrganizationId::generate(),
                project: ProjectId::generate(),
            },
            sandbox: SandboxId::generate(),
            generation: Generation::FIRST,
            fence: Fence::FIRST.next().unwrap(),
        };
        let policy = serde_json::json!({
            "version": 1, "revision": 1, "project": lease.scope.project,
            "grants": ["checkpoint"], "host": "", "addresses": [],
            "port": 443, "tool_digest": ""
        });
        let issuer =
            orion_policy::Issuer::new(&serde_json::to_vec(&policy).unwrap(), &[13; 32]).unwrap();
        let (stream, peer) = UnixStream::pair().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        let session = Session::managed(stream, lease, [4; 32], boot_ms() + 10000, Arc::new(issuer));
        // Simulate an already admitted session on its last ordinary call.
        session.gate.lock().unwrap().history.as_mut().unwrap().next = MAX_CALLS;
        (Arc::new(session), peer)
    }

    fn execute(session: Arc<Session>) -> thread::JoinHandle<Result<Streams>> {
        thread::spawn(move || {
            session.send(
                RequestId::generate(),
                Action::Exec {
                    component: "read".into(),
                    limit: 1,
                },
                3000,
            )
        })
    }

    fn reply(peer: &mut UnixStream, cmd: &Command, stdout: String) {
        write_frame(
            peer,
            &Reply {
                id: cmd.id,
                sequence: cmd.sequence,
                result: Ok(Streams {
                    stdout,
                    ..Streams::default()
                }),
            },
        )
        .unwrap();
    }

    #[test]
    fn withdrawal_drains_one_exec_then_uses_only_the_reserved_terminal_slot() {
        for action in [Action::Terminate, Action::HibernateStored] {
            let (session, mut peer) = pair();
            let stale = session.clone();
            let exec = execute(session.clone());
            let first: Command = read_frame(&mut peer).unwrap();
            assert_eq!(first.sequence, MAX_CALLS);
            let capture = matches!(action, Action::HibernateStored);
            let ticket = RequestId::generate();
            let terminal = thread::spawn(move || session.send(ticket, action, 2000));
            let end = Instant::now() + Duration::from_secs(1);
            while !stale.gate.lock().unwrap().closing {
                assert!(Instant::now() < end);
                thread::yield_now();
            }
            assert!(matches!(
                stale.send(RequestId::generate(), Action::Rewind, 100),
                Err(Code::Unavailable)
            ));
            reply(&mut peer, &first, "1".into());
            assert_eq!(exec.join().unwrap().unwrap().stdout, "1");
            let last: Command = read_frame(&mut peer).unwrap();
            assert_eq!((last.sequence, last.id), (MAX_CALLS + 1, ticket));
            assert_eq!(matches!(last.action, Action::HibernateStored), capture);
            reply(
                &mut peer,
                &last,
                if capture {
                    "ab".repeat(32)
                } else {
                    String::new()
                },
            );
            let result = terminal.join().unwrap().unwrap();
            if capture {
                assert_eq!(result.checkpoint(), Ok([0xab; 32]));
            }
            assert_eq!(peer.read(&mut [0; 1]).unwrap(), 0);
        }
    }

    #[test]
    fn withdrawal_timeout_closes_the_session_without_sending_another_frame() {
        let (session, mut peer) = pair();
        let exec = execute(session.clone());
        let _: Command = read_frame(&mut peer).unwrap();
        assert!(matches!(
            session.send(RequestId::generate(), Action::HibernateStored, 50),
            Err(Code::DeadlineExceeded)
        ));
        assert_eq!(peer.read(&mut [0; 1]).unwrap(), 0);
        assert!(matches!(exec.join().unwrap(), Err(Code::OutcomeUnknown)));
        assert!(matches!(
            session.send(RequestId::generate(), Action::Terminate, 100),
            Err(Code::Unavailable)
        ));
    }
}
