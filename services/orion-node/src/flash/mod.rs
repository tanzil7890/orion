//! The same process owns the local lifecycle model and these two single-use slots.
//! Exec uses the lease directory directly. No lifecycle lock is needed for it.
mod session;
mod slot;
use orion_domain::{Phase, RequestId, SandboxId, Scope};
use orion_errors::{Code, Result};
pub use orion_protocol::flash::{Action, Streams};
use orion_protocol::{Lease, flash::*, monotonic_ms};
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
type Directory = HashMap<(Scope, SandboxId), Arc<Session>>;
#[derive(Clone, Default)]
pub struct Pool {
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
    pub fn bind() -> io::Result<Self> {
        if rustix::process::geteuid().as_raw() != NODE_UID
            || rustix::process::getegid().as_raw() != NODE_UID
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let path = "/run/orion-flash/control.sock";
        let listener = UnixListener::bind(path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o660))?;
        let pool = Pool::default();
        let spares = pool.spares.clone();
        thread::Builder::new().spawn(move || {
            for stream in listener.incoming().flatten() {
                match Spare::accept(stream) {
                    Ok(slot) => {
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
    pub fn capacity(&self) -> usize {
        self.spares
            .lock()
            .map_or(0, |s| s.iter().filter(|s| idle(&s.stream)).count())
    }
    pub fn ready(&self) -> bool {
        self.capacity() > 0
            || self
                .active
                .lock()
                .is_ok_and(|d| d.values().any(|s| s.alive()))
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
            .cloned()
            .ok_or(Code::NotFound)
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
            .map(|d| {
                d.iter()
                    .filter_map(|(&(tenant, id), s)| (tenant == scope && !s.alive()).then_some(id))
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
        if !matches!(action, Action::Exec { .. } | Action::Rewind) {
            return Err(Code::UnsupportedCapability);
        }
        self.get(scope, id)?.send(request, action, ms)
    }
    pub fn cancel(&self, scope: Scope, id: SandboxId, request: RequestId) -> Result<()> {
        self.get(scope, id)?.cancel(request)
    }
}
impl Backend for Pool {
    fn registration(&self) -> Registration {
        flash_registration()
    }
    fn create(&mut self, c: Context) -> Result<()> {
        c.check(0)?;
        let key = (c.scope, c.sandbox);
        if self.get(c.scope, c.sandbox).is_ok() {
            return self.check(c).map(|_| ());
        }
        let s = Arc::new(Session::new(self.acquire()?.stream, lease(c)));
        s.send(RequestId::generate(), Action::Create, c.deadline - c.now)?;
        self.active
            .lock()
            .map_err(|_| Code::Unavailable)?
            .insert(key, s);
        Ok(())
    }
    fn inspect(&self, c: Context) -> Result<Phase> {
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
        self.check(from)?;
        if from.scope != to.scope || from.sandbox == to.sandbox {
            return Err(Code::InvalidArgument);
        }
        self.create(to)
    }
    fn hibernate(&mut self, _: Context) -> Result<()> {
        Err(Code::UnsupportedCapability)
    }
    fn restore(&mut self, _: Context) -> Result<()> {
        Err(Code::UnsupportedCapability)
    }
    fn terminate(&mut self, c: Context) -> Result<()> {
        c.check(0)?;
        let key = (c.scope, c.sandbox);
        let mut d = self.active.lock().map_err(|_| Code::Unavailable)?;
        let Some(s) = d.get(&key) else { return Ok(()) };
        if c.fence != s.lease.fence
            || !(c.generation == s.lease.generation || c.generation == s.lease.generation.next()?)
        {
            return Err(Code::StaleFence);
        }
        let s = d.remove(&key).ok_or(Code::Internal)?;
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
