//! Operator-enrolled execution on authenticated, single-use Linux slots.
//! Only the activation agent owns the signer and can mutate slot ownership.
use super::*;
use crate::activation::{Agent, Deadline, Runner, Status};
use orion_placement::{Lease as GrantLease, Node};
use orion_protocol::activation::{Command as Admission, Signer};
use std::path::Path;

struct Slot {
    grant: GrantLease,
    session: Arc<Session>,
}

/// In-process handle for the trusted data plane. No database or control
/// round trip on execution, and no API to create, renew or stop a worker.
#[derive(Clone)]
pub struct LiveSessions {
    scope: Scope,
    slots: Arc<Mutex<HashMap<SandboxId, Slot>>>,
    spares: Arc<Mutex<Vec<Spare>>>,
}

impl LiveSessions {
    pub fn capacity(&self) -> usize {
        self.spares.lock().map_or(0, |spares| {
            spares
                .iter()
                .filter(|s| idle(&s.stream) && s.verify().is_ok())
                .count()
        })
    }

    fn get(&self, scope: Scope, lease: GrantLease) -> Result<Arc<Session>> {
        if scope != self.scope {
            return Err(Code::Forbidden);
        }
        let slots = self.slots.lock().map_err(|_| Code::Unavailable)?;
        let entry = slots.get(&lease.sandbox).ok_or(Code::Unavailable)?;
        if entry.grant != lease {
            return Err(Code::StaleFence);
        }
        Ok(entry.session.clone())
    }

    pub fn dispatch(
        &self,
        scope: Scope,
        lease: GrantLease,
        id: RequestId,
        action: Action,
        timeout_ms: u64,
    ) -> Result<Streams> {
        if !matches!(action, Action::Exec { .. } | Action::Rewind) {
            return Err(Code::UnsupportedCapability);
        }
        self.get(scope, lease)?.send(id, action, timeout_ms)
    }
}

pub struct LiveRunner {
    pool: Pool,
    sessions: LiveSessions,
    workers: HashMap<SandboxId, (GrantLease, slot::Worker)>,
}
impl LiveRunner {
    /// There is deliberately no unguarded constructor. Starting a VM requires
    /// a verified command and a durable intent in the node's private journal.
    pub fn bind(
        root: &Path,
        scope: Scope,
        node: Node,
        control: [u8; 32],
        key: Signer,
    ) -> Result<(Agent<Self>, LiveSessions)> {
        node.validate()?;
        if node.template != "flash.v2"
            || node.template_digest != Hello::current().template_digest()
            || node.capabilities != flash_registration().capabilities
            || node.network_class != "none"
            || node.capacity.slots > 2
        {
            return Err(Code::IncompatibleTemplate);
        }
        let pool = Pool::bind(true, scope.project).map_err(|_| Code::Unavailable)?;
        let sessions = LiveSessions {
            scope,
            slots: Default::default(),
            spares: pool.spares.clone(),
        };
        let runner = Self {
            pool,
            sessions: sessions.clone(),
            workers: HashMap::new(),
        };
        Ok((Agent::open(root, node, control, key, runner)?, sessions))
    }

    fn exited(&mut self, cmd: &Admission, wait_ms: u32) -> Result<bool> {
        if cmd.scope != self.sessions.scope {
            return Err(Code::Forbidden);
        }
        let id = cmd.lease.sandbox;
        let (grant, worker) = self.workers.get(&id).ok_or(Code::OutcomeUnknown)?;
        if *grant != cmd.lease {
            return Err(Code::StaleFence);
        }
        if !worker.exited(wait_ms).map_err(|_| Code::OutcomeUnknown)? {
            return Ok(false);
        }
        if let Some(slot) = self
            .sessions
            .slots
            .lock()
            .map_err(|_| Code::Unavailable)?
            .remove(&id)
        {
            slot.session.retire();
        }
        self.workers.remove(&id);
        Ok(true)
    }
}
impl Drop for LiveRunner {
    fn drop(&mut self) {
        if let Ok(mut slots) = self.sessions.slots.lock() {
            for (_, slot) in slots.drain() {
                slot.session.retire();
            }
        }
    }
}

impl Runner for LiveRunner {
    fn start(&mut self, cmd: &Admission, deadline: Deadline) -> Result<Status> {
        if cmd.scope != self.sessions.scope {
            return Err(Code::Forbidden);
        }
        let grant = cmd.lease;
        if self.workers.contains_key(&grant.sandbox) {
            return Err(Code::StaleFence);
        }
        let binding = assignment_digest(cmd.scope, grant, cmd.digest)?;
        let lease = Lease {
            scope: cmd.scope,
            sandbox: grant.sandbox,
            generation: grant.generation,
            fence: grant.fence,
        };
        let issuer = self.pool.issuer.clone().ok_or(Code::Forbidden)?;
        let (stream, worker) = self.pool.acquire()?.pin().map_err(|_| Code::Unavailable)?;
        // Preserve the exact process even when the Start reply is lost.
        self.workers.insert(grant.sandbox, (grant, worker));
        let s = Session::managed(stream, lease, binding, deadline.as_millis(), issuer);
        s.send(cmd.ticket, Action::Create, 1000)?;
        self.sessions
            .slots
            .lock()
            .map_err(|_| Code::Unavailable)?
            .insert(
                grant.sandbox,
                Slot {
                    grant,
                    session: Arc::new(s),
                },
            );
        Ok(Status::Ready(deadline))
    }
    fn inspect(&mut self, cmd: &Admission) -> Result<Status> {
        // Inspect the exact worker and broker stream. A locally cached
        // deadline, an empty pool, or a replacement PID proves nothing.
        if self.exited(cmd, 0)? {
            return Ok(Status::Stopped);
        }
        let s = self.sessions.get(cmd.scope, cmd.lease)?;
        s.send(RequestId::generate(), Action::Inspect, 500)?;
        Ok(Status::Ready(Deadline::from_local_millis(s.expires())?))
    }
    fn renew(&mut self, cmd: &Admission, deadline: Deadline) -> Result<Status> {
        let s = self.sessions.get(cmd.scope, cmd.lease)?;
        s.send(
            cmd.ticket,
            Action::Renew {
                until: deadline.as_millis(),
            },
            500,
        )?;
        Ok(Status::Ready(Deadline::from_local_millis(s.expires())?))
    }
    fn stop(&mut self, cmd: &Admission) -> Result<Status> {
        let s = self.sessions.get(cmd.scope, cmd.lease)?;
        self.sessions
            .slots
            .lock()
            .map_err(|_| Code::Unavailable)?
            .remove(&cmd.lease.sandbox);
        let ack = s.send(cmd.ticket, Action::Terminate, 1000);
        s.retire();
        // The worker replies after broker authorization and VM teardown.
        // Require its exit too. A missing acknowledgement or uncertain exit
        // keeps the handle for a later signed inspection.
        ack?;
        Ok(if self.exited(cmd, 750)? {
            Status::Stopped
        } else {
            Status::Unknown
        })
    }
}
