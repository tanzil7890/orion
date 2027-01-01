//! Operator-enrolled execution on authenticated, single-use Linux slots.
//! Only the activation agent owns the signer and can mutate slot ownership.
use super::*;
use crate::activation::{Agent, Deadline, Runner, Status, storage_profile};
use orion_placement::{Lease as GrantLease, Node};
use orion_protocol::activation::{Action as Intent, Command as Admission, Signer};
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
    policy_digest: String,
    slots: Arc<Mutex<HashMap<SandboxId, Slot>>>,
    spares: Arc<Mutex<Vec<Spare>>>,
}

impl LiveSessions {
    /// A fully occupied node can still pass a heartbeat. An empty pool
    /// alone never certifies presence or absence of a particular worker.
    pub fn ready(&self) -> bool {
        self.capacity() > 0
            || self
                .slots
                .lock()
                .is_ok_and(|slots| slots.values().any(|slot| slot.session.alive()))
    }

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

    /// Replay and stream control require the same current grant as execution.
    /// Never substitute the deadline in a route credential for worker state.
    pub fn route_budget(
        &self,
        scope: Scope,
        lease: GrantLease,
        policy_digest: &str,
    ) -> Result<u64> {
        if policy_digest != self.policy_digest {
            return Err(Code::Forbidden);
        }
        let session = self.get(scope, lease)?;
        if !session.alive() {
            return Err(Code::Unavailable);
        }
        session
            .expires()
            .checked_sub(boot_ms())
            .filter(|ms| *ms > 0)
            .ok_or(Code::DeadlineExceeded)
    }

    pub fn cancel(&self, scope: Scope, lease: GrantLease, id: RequestId) -> Result<()> {
        self.get(scope, lease)?.cancel(id)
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
    workers: HashMap<SandboxId, Pinned>,
}

struct Pinned {
    grant: GrantLease,
    worker: slot::Worker,
    // On a stored assignment, death without a broker receipt proves
    // neither data deletion nor checkpoint publication.
    on_exit: Status,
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
            || (node.capabilities != flash_registration().capabilities && !storage_profile(&node))
            || node.network_class != "none"
            || node.capacity.slots > 2
        {
            return Err(Code::IncompatibleTemplate);
        }
        let pool = Pool::bind(true, scope.project).map_err(|_| Code::Unavailable)?;
        if storage_profile(&node) && !pool.permits(Grant::Checkpoint) {
            return Err(Code::Forbidden);
        }
        let sessions = LiveSessions {
            scope,
            policy_digest: pool
                .issuer
                .as_ref()
                .ok_or(Code::Forbidden)?
                .policy()
                .digest()?,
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

    fn exited(&mut self, cmd: &Admission, wait_ms: u32) -> Result<Option<Status>> {
        if cmd.scope != self.sessions.scope {
            return Err(Code::Forbidden);
        }
        let id = cmd.lease.sandbox;
        let pinned = self.workers.get(&id).ok_or(Code::OutcomeUnknown)?;
        if pinned.grant != cmd.lease {
            return Err(Code::StaleFence);
        }
        if !pinned
            .worker
            .exited(wait_ms)
            .map_err(|_| Code::OutcomeUnknown)?
        {
            return Ok(None);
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
        let status = pinned.on_exit;
        self.workers.remove(&id);
        Ok(Some(status))
    }

    fn withdraw(&mut self, cmd: &Admission, action: Action, timeout: u64) -> Result<Status> {
        let s = self.sessions.get(cmd.scope, cmd.lease)?;
        let pinned = self
            .workers
            .get_mut(&cmd.lease.sandbox)
            .ok_or(Code::OutcomeUnknown)?;
        if pinned.grant != cmd.lease {
            return Err(Code::StaleFence);
        }
        // send closes admission before waiting for any in-flight dispatch.
        // Even sessions cloned before this withdrawal observe the same gate.
        let ack = s.send(cmd.ticket, action, timeout);
        s.retire();
        self.sessions
            .slots
            .lock()
            .map_err(|_| Code::Unavailable)?
            .remove(&cmd.lease.sandbox);
        // Preserve a successful acknowledgement while waiting on the
        // original pidfd. A delayed exit can be resolved by inspection.
        let output = ack?;
        pinned.on_exit = match cmd.action {
            Intent::Stop => Status::Stopped,
            Intent::Hibernate => Status::Hibernated {
                checkpoint: output.checkpoint()?,
            },
            _ => return Err(Code::Forbidden),
        };
        Ok(self.exited(cmd, 500)?.unwrap_or(Status::Unknown))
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
        let (action, timeout, on_exit) = match cmd.action {
            Intent::Start => (Action::Create, 1000, Status::Stopped),
            Intent::StartStored => (Action::CreateStored, 1000, Status::Unknown),
            Intent::Resume { checkpoint } => {
                (Action::ResumeStored { checkpoint }, 2500, Status::Unknown)
            }
            _ => return Err(Code::Forbidden),
        };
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
        self.workers.insert(
            grant.sandbox,
            Pinned {
                grant,
                worker,
                on_exit,
            },
        );
        let s = Session::managed(stream, lease, binding, deadline.as_millis(), issuer);
        s.send(cmd.ticket, action, timeout)?;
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
        if let Some(status) = self.exited(cmd, 0)? {
            return Ok(status);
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
        self.withdraw(cmd, Action::Terminate, 1000)
    }
    fn hibernate(&mut self, cmd: &Admission) -> Result<Status> {
        self.withdraw(cmd, Action::HibernateStored, 2100)
    }
}
