//! The same process owns the local lifecycle model and these two single-use slots.
//! Exec uses the lease directory directly. No lifecycle lock is needed for it.
#[cfg(feature = "dev-reconcile")]
mod live;
mod session;
mod slot;
#[cfg(feature = "dev-reconcile")]
pub use live::{LiveRunner, LiveSessions};
use orion_domain::{Phase, RequestId, SandboxId, Scope};
use orion_errors::{Code, Result};
pub use orion_protocol::flash::{Action, Grant, Streams};
use orion_protocol::{Lease, flash::*};
use orion_runtime_api::*;
use session::Session;
use slot::Spare;
use std::{
    collections::HashMap,
    fs, io,
    os::unix::{fs::PermissionsExt, net::UnixListener},
    sync::{Arc, Mutex},
    thread,
    time::Instant,
};
// After retirement retain only the fence until lifecycle deletion. A dead
// runner must release its descriptor and call history even without DELETE.
struct Entry {
    owner: Lease,
    sleeping: bool,
    session: Option<Arc<Session>>,
}
impl Entry {
    fn collect(&mut self) -> bool {
        if self.session.as_ref().is_some_and(|s| !s.alive()) {
            self.session = None;
        }
        self.session.is_none() && !self.sleeping
    }
}
type Directory = HashMap<(Scope, SandboxId), Entry>;
#[derive(Clone, Default)]
pub struct Pool {
    issuer: Option<Arc<orion_policy::Issuer>>,
    spares: Arc<Mutex<Vec<Spare>>>,
    active: Arc<Mutex<Directory>>,
}
fn lease(c: Context) -> Lease {
    Lease {
        scope: c.scope,
        sandbox: c.sandbox,
        generation: c.generation,
        fence: c.fence,
    }
}
impl Pool {
    pub fn bind(brokered: bool, project: orion_domain::ProjectId) -> io::Result<Self> {
        if rustix::process::geteuid().as_raw() != NODE_UID
            || rustix::process::getegid().as_raw() != NODE_UID
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let path = "/run/orion-flash/control.sock";
        let listener = UnixListener::bind(path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o660))?;
        let issuer = if brokered {
            let cfg = std::path::Path::new("/run/orion-flash-config");
            let issuer = orion_policy::Issuer::new(
                &fs::read(cfg.join("policy"))?,
                &fs::read(cfg.join("issuer"))?,
            )
            .map_err(|_| io::ErrorKind::InvalidInput)?;
            if issuer.policy().project != project
                || issuer.public() != fs::read(cfg.join("public"))?
                || issuer.bundle().map_err(|_| io::ErrorKind::InvalidInput)?
                    != fs::read(cfg.join("bundle"))?
            {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            Some(Arc::new(issuer))
        } else {
            None
        };
        let pool = Self {
            issuer,
            ..Default::default()
        };
        let spares = pool.spares.clone();
        let active = pool.active.clone();
        thread::Builder::new().spawn(move || {
            for stream in listener.incoming().flatten() {
                match Spare::accept(stream) {
                    Ok(slot) => {
                        // A new worker replaces a process that may have expired.
                        if let Ok(mut map) = active.lock() {
                            for entry in map.values_mut() {
                                entry.collect();
                            }
                        }
                        let Ok(mut slots) = spares.lock() else { break };
                        slots.retain(|s| idle(&s.stream));
                        if slots.len() < 2 {
                            slots.push(slot)
                        }
                    }
                    Err(e) => eprintln!("Flash rejected runner admission {e}"),
                }
            }
        })?;
        Ok(pool)
    }
    pub fn brokered(&self) -> bool {
        self.issuer.is_some()
    }
    pub fn permits(&self, g: Grant) -> bool {
        self.issuer
            .as_ref()
            .is_some_and(|i| i.policy().authorize(g).is_ok())
    }
    fn start(&self, c: Context, action: Action) -> Result<Arc<Session>> {
        let mut s = Session::new(self.acquire()?.stream, lease(c));
        s.issuer = self.issuer.clone();
        s.send(RequestId::generate(), action, c.deadline - c.now)?;
        Ok(Arc::new(s))
    }
    pub fn capacity(&self) -> usize {
        self.spares
            .lock()
            .map_or(0, |s| s.iter().filter(|s| idle(&s.stream)).count())
    }
    pub fn ready(&self) -> bool {
        self.capacity() > 0
            || self.active.lock().is_ok_and(|d| {
                d.values()
                    .any(|e| e.session.as_ref().is_some_and(|s| s.alive()))
            })
    }
    fn acquire(&self) -> Result<Spare> {
        let start = Instant::now();
        let mut slots = self.spares.lock().map_err(|_| Code::Unavailable)?;
        while let Some(slot) = slots.pop() {
            if idle(&slot.stream) && slot.verify().is_ok() {
                eprintln!("ORION_ACQUIRE_NS {}", start.elapsed().as_nanos());
                return Ok(slot);
            }
        }
        Err(Code::ResourceExhausted)
    }
    fn get(&self, scope: Scope, id: SandboxId) -> Result<Arc<Session>> {
        self.active
            .lock()
            .map_err(|_| Code::Unavailable)?
            .get(&(scope, id))
            .ok_or(Code::NotFound)?
            .session
            .clone()
            .ok_or(Code::Unavailable)
    }
    fn check(&self, c: Context) -> Result<Arc<Session>> {
        c.check(0)?;
        let s = self.get(c.scope, c.sandbox)?;
        if s.lease != lease(c) {
            return Err(Code::StaleFence);
        }
        if !s.alive() {
            return Err(Code::Unavailable);
        }
        Ok(s)
    }
    pub fn lost(&self, scope: Scope) -> Vec<SandboxId> {
        self.active
            .lock()
            .map(|mut d| {
                d.iter_mut()
                    .filter_map(|(&(tenant, id), e)| (tenant == scope && e.collect()).then_some(id))
                    .collect()
            })
            .unwrap_or_default()
    }
    pub fn dispatch(
        &self,
        scope: Scope,
        id: SandboxId,
        request: RequestId,
        action: Action,
        ms: u64,
    ) -> Result<Streams> {
        if !(matches!(action, Action::Exec { .. } | Action::Rewind)
            || self.brokered()
                && matches!(action, Action::Capability { .. } | Action::Module { .. }))
        {
            return Err(Code::UnsupportedCapability);
        }
        self.get(scope, id)?.send(request, action, ms)
    }
    pub fn cancel(&self, scope: Scope, id: SandboxId, request: RequestId) -> Result<()> {
        self.get(scope, id)?.cancel(request)
    }
}
fn checkpoint_error(e: Code) -> Code {
    match e {
        Code::IncompatibleTemplate | Code::Forbidden | Code::ResourceExhausted | Code::Conflict => {
            e
        }
        _ => Code::OutcomeUnknown,
    }
}
impl Backend for Pool {
    fn registration(&self) -> Registration {
        use orion_domain::Capability;
        let mut info = flash_registration();
        if self.brokered() {
            info.template = "flash.v2";
            for (g, cap) in [
                (Grant::Read, Capability::Filesystem),
                (Grant::Fetch, Capability::NetworkProxy),
                (Grant::Checkpoint, Capability::DurableCheckpoint),
            ] {
                if self.permits(g) {
                    info.capabilities.insert(cap);
                }
            }
        }
        info
    }
    fn create(&mut self, c: Context) -> Result<()> {
        c.check(0)?;
        let key = (c.scope, c.sandbox);
        if self
            .active
            .lock()
            .map_err(|_| Code::Unavailable)?
            .contains_key(&key)
        {
            return self.check(c).map(|_| ());
        }
        let s = self.start(c, Action::Create)?;
        self.active.lock().map_err(|_| Code::Unavailable)?.insert(
            key,
            Entry {
                owner: s.lease,
                sleeping: false,
                session: Some(s),
            },
        );
        Ok(())
    }
    fn inspect(&self, c: Context) -> Result<Phase> {
        if self
            .active
            .lock()
            .map_err(|_| Code::Unavailable)?
            .get(&(c.scope, c.sandbox))
            .is_some_and(|s| s.owner == lease(c) && s.sleeping)
        {
            return Ok(Phase::Hibernated);
        }
        self.check(c)?;
        Ok(Phase::Ready)
    }
    fn exec(&mut self, c: Context, execution: Execution<'_>, limit: usize) -> Result<Output> {
        let Execution::Component(name) = execution else {
            return Err(Code::UnsupportedCapability);
        };
        let result = self.check(c)?.send(
            RequestId::generate(),
            Action::Exec {
                component: name.to_owned(),
                limit,
            },
            c.deadline - c.now,
        )?;
        Ok(Output {
            stdout: result.stdout.into_bytes(),
            stderr: result.stderr.into_bytes(),
            exit_code: result.exit_code,
        })
    }
    fn rewind(&mut self, c: Context) -> Result<()> {
        self.check(c)?
            .send(RequestId::generate(), Action::Rewind, c.deadline - c.now)?;
        Ok(())
    }
    fn clone_template(&mut self, from: Context, to: Context) -> Result<()> {
        let source = self.check(from)?;
        if from.scope != to.scope || from.sandbox == to.sandbox {
            return Err(Code::InvalidArgument);
        }
        if self.brokered() {
            source.send(
                RequestId::generate(),
                Action::CheckClone,
                from.deadline - from.now,
            )?;
        }
        self.create(to)
    }
    fn hibernate(&mut self, c: Context) -> Result<()> {
        c.check(0)?;
        if !self.permits(Grant::Checkpoint) {
            return Err(Code::UnsupportedCapability);
        }
        let mut d = self.active.lock().map_err(|_| Code::Unavailable)?;
        let e = d.get_mut(&(c.scope, c.sandbox)).ok_or(Code::NotFound)?;
        if e.owner.generation.next()? != c.generation || e.owner.fence != c.fence || e.sleeping {
            return Err(Code::StaleFence);
        }
        // Even a rejected transition consumes a lifecycle generation. Keep the
        // fence current so a failed sandbox can still be explicitly deleted.
        e.owner = lease(c);
        let s = e.session.take().ok_or(Code::OutcomeUnknown)?;
        let result = s.send(RequestId::generate(), Action::Hibernate, c.deadline - c.now);
        s.retire();
        result.map_err(checkpoint_error)?;
        e.sleeping = true;
        Ok(())
    }
    fn restore(&mut self, c: Context) -> Result<()> {
        c.check(0)?;
        if !self.permits(Grant::Checkpoint) {
            return Err(Code::UnsupportedCapability);
        }
        let mut d = self.active.lock().map_err(|_| Code::Unavailable)?;
        let e = d.get_mut(&(c.scope, c.sandbox)).ok_or(Code::NotFound)?;
        if !e.sleeping || e.owner.generation.next()? != c.generation || e.owner.fence != c.fence {
            return Err(Code::StaleFence);
        }
        e.owner = lease(c);
        e.sleeping = false;
        e.session = Some(self.start(c, Action::Resume).map_err(checkpoint_error)?);
        Ok(())
    }
    fn terminate(&mut self, c: Context) -> Result<()> {
        c.check(0)?;
        let key = (c.scope, c.sandbox);
        let mut d = self.active.lock().map_err(|_| Code::Unavailable)?;
        let Some(s) = d.get(&key) else { return Ok(()) };
        if c.fence != s.owner.fence
            || !(c.generation == s.owner.generation || c.generation == s.owner.generation.next()?)
        {
            return Err(Code::StaleFence);
        }
        if self.brokered() && s.session.as_ref().is_none_or(|s| !s.alive()) {
            let done = self.start(c, Action::Discard)?;
            done.retire();
            d.remove(&key);
            return Ok(());
        }
        let Some(s) = d.remove(&key).ok_or(Code::Internal)?.session else {
            return Ok(());
        };
        drop(d);
        if s.alive() {
            let result = s.send(RequestId::generate(), Action::Terminate, c.deadline - c.now);
            s.retire();
            if result.is_err() {
                return Err(Code::OutcomeUnknown);
            }
        } else {
            s.retire()
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orion_domain::{Fence, Generation, OrganizationId, ProjectId};
    use orion_protocol::{read_frame, write_frame};
    use std::{io::Read, os::unix::net::UnixStream, time::Duration};
    fn pair() -> (Pool, Context, UnixStream) {
        let pool = Pool::default();
        let c = Context {
            scope: Scope {
                org: OrganizationId::generate(),
                project: ProjectId::generate(),
            },
            sandbox: SandboxId::generate(),
            generation: Generation::FIRST,
            fence: Fence::FIRST,
            now: 0,
            deadline: 1000,
            cancelled: false,
        };
        let (node, peer) = UnixStream::pair().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let owner = lease(c);
        pool.active.lock().unwrap().insert(
            (c.scope, c.sandbox),
            Entry {
                owner,
                sleeping: false,
                session: Some(Arc::new(Session::new(node, owner))),
            },
        );
        (pool, c, peer)
    }
    #[test]
    fn stale_and_retired_slots_never_change_ownership() {
        let (mut pool, c, peer) = pair();
        assert_eq!(
            pool.inspect(Context {
                fence: Fence::new(2).unwrap(),
                ..c
            }),
            Err(Code::StaleFence)
        );
        assert_eq!(
            pool.inspect(Context {
                scope: Scope {
                    project: ProjectId::generate(),
                    ..c.scope
                },
                ..c
            }),
            Err(Code::NotFound)
        );
        drop(peer);
        assert_eq!(pool.lost(c.scope), [c.sandbox]);
        assert_eq!(pool.create(c), Err(Code::Unavailable));
        assert_eq!(
            pool.terminate(Context {
                generation: Generation::new(3).unwrap(),
                ..c
            }),
            Err(Code::StaleFence)
        );
        pool.terminate(Context {
            generation: Generation::new(2).unwrap(),
            ..c
        })
        .unwrap();
        assert!(pool.lost(c.scope).is_empty());
    }
    #[test]
    fn cancellation_only_interrupts_the_requested_call() {
        let (pool, c, mut peer) = pair();
        let request = RequestId::generate();
        let sender = pool.clone();
        let join = thread::spawn(move || {
            sender.dispatch(
                c.scope,
                c.sandbox,
                request,
                Action::Exec {
                    component: "spin".into(),
                    limit: 1,
                },
                2000,
            )
        });
        let cmd: Command = read_frame(&mut peer).unwrap();
        assert_eq!(
            pool.cancel(c.scope, c.sandbox, RequestId::generate()),
            Err(Code::NotFound)
        );
        assert!(matches!(
            pool.dispatch(
                c.scope,
                c.sandbox,
                RequestId::generate(),
                Action::Rewind,
                500
            ),
            Err(Code::Conflict)
        ));
        pool.cancel(c.scope, c.sandbox, request).unwrap();
        assert_eq!(peer.read(&mut [0; 1]).unwrap(), 0);
        write_frame(
            &mut peer,
            &Reply {
                id: cmd.id,
                sequence: cmd.sequence,
                result: Err(Code::Cancelled),
            },
        )
        .unwrap();
        assert!(matches!(join.join().unwrap(), Err(Code::Cancelled)));
        assert_eq!(pool.lost(c.scope), [c.sandbox]);
    }
    #[test]
    fn mismatched_reply_cannot_be_replayed() {
        let (pool, c, mut peer) = pair();
        let join = thread::spawn(move || {
            let cmd: Command = read_frame(&mut peer).unwrap();
            write_frame(
                &mut peer,
                &Reply {
                    id: cmd.id,
                    sequence: cmd.sequence + 1,
                    result: Ok(Streams::default()),
                },
            )
            .unwrap()
        });
        let r = pool.dispatch(
            c.scope,
            c.sandbox,
            RequestId::generate(),
            Action::Rewind,
            500,
        );
        assert!(matches!(r, Err(Code::OutcomeUnknown)));
        join.join().unwrap();
        assert_eq!(pool.inspect(c), Err(Code::Unavailable));
    }
}
