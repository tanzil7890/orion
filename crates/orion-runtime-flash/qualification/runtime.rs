//! Compiled only in the verified native runner graph. No guest-selected host calls.
use engine::{Sandbox, SandboxBuilder, sandbox::snapshot::Snapshot};
use orion_domain::{Phase, SandboxId, Scope};
use orion_errors::{Code, Result};
use orion_runtime_api::*;
use std::{
    collections::HashMap,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

pub struct Flash {
    template: Arc<Snapshot>,
    copies: HashMap<(Scope, SandboxId), (Context, Sandbox)>,
    pub cancelled: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
}

fn seed(guest: &mut Sandbox) -> Result<()> {
    let mut data = vec![0u8; 16];
    getrandom::fill(&mut data).map_err(|_| Code::Unavailable)?;
    if data[..8] == [0; 8] || guest.call::<i32>("OrionSeed", data).ok() != Some(0) {
        return Err(Code::IncompatibleTemplate);
    }
    Ok(())
}
impl Flash {
    pub fn load() -> Result<Self> {
        let image = include_bytes!(env!("ORION_GUEST"));
        let builder = SandboxBuilder::from_bytes(image.to_vec());
        if builder.shared_mem_size().map_err(|_| Code::Unavailable)? > 64 * 1024 * 1024 {
            return Err(Code::ResourceExhausted);
        }
        let mut guest = super::build(builder).map_err(|_| Code::Unavailable)?;
        let template = guest.snapshot().map_err(|_| Code::IncompatibleTemplate)?;
        Ok(Self::from_template(template))
    }
    pub(super) fn from_template(template: Arc<Snapshot>) -> Self {
        Self {
            template,
            copies: HashMap::new(),
            cancelled: None,
        }
    }
    fn validate(&self, c: Context) -> Result<()> {
        c.check(0)?;
        let (owner, _) = self
            .copies
            .get(&(c.scope, c.sandbox))
            .ok_or(Code::NotFound)?;
        if owner.fence != c.fence || owner.generation != c.generation {
            return Err(Code::StaleFence);
        }
        Ok(())
    }
}
fn encode(name: &str) -> Result<Vec<u8>> {
    let (op, input) = match name {
        "read" => (2, ""),
        "increment" => (3, ""),
        "fixture" => (4, ""),
        "fail" => (5, ""),
        "identity" => (6, ""),
        "trap" => (7, ""),
        "spin" => (8, ""),
        "flood" => (9, ""),
        _ => (
            1,
            name.strip_prefix("echo:")
                .filter(|s| (1..=128).contains(&s.len()))
                .ok_or(Code::InvalidArgument)?,
        ),
    };
    let mut packet = vec![1, op, input.len() as u8];
    packet.extend_from_slice(input.as_bytes());
    Ok(packet)
}
fn decode(frame: &[u8], limit: usize) -> Result<Output> {
    let [1, code @ 0..=1, out, err, data @ ..] = frame else {
        return Err(Code::Internal);
    };
    if *out as usize + *err as usize != data.len() {
        return Err(Code::Internal);
    }
    if data.len() > limit {
        return Err(Code::ResourceExhausted);
    }
    let (stdout, stderr) = data.split_at(*out as usize);
    Ok(Output {
        stdout: stdout.to_vec(),
        stderr: stderr.to_vec(),
        exit_code: i32::from(*code),
    })
}
fn invoke(
    guest: &mut Sandbox,
    packet: Vec<u8>,
    budget: Duration,
    cancelled: Option<Arc<dyn Fn() -> bool + Sync + Send>>,
) -> Result<Vec<u8>> {
    let end = Instant::now() + budget;
    let interrupt = guest.interrupt_handle();
    let (done, rx) = mpsc::channel::<()>();
    thread::scope(|scope| {
        // Retry if the timer fires between dispatch and entry to the vCPU.
        let timer = thread::Builder::new()
            .spawn_scoped(scope, move || {
                let mut reason = None;
                loop {
                    if Instant::now() >= end {
                        reason.get_or_insert(Code::DeadlineExceeded);
                    }
                    if cancelled.as_ref().is_some_and(|f| f()) {
                        reason.get_or_insert(Code::Cancelled);
                    }
                    if reason.is_some() && interrupt.kill() {
                        return reason;
                    }
                    let tick = end
                        .saturating_duration_since(Instant::now())
                        .clamp(Duration::from_micros(100), Duration::from_millis(2));
                    match rx.recv_timeout(tick) {
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        _ => return reason,
                    }
                }
            })
            .map_err(|_| Code::Unavailable)?;
        let result = guest.call::<Vec<u8>>("OrionInvoke", packet);
        drop(done);
        if let Some(code) = timer.join().map_err(|_| Code::Internal)? {
            return Err(code);
        }
        if Instant::now() >= end {
            return Err(Code::DeadlineExceeded);
        }
        result.map_err(|_| Code::Internal)
    })
}
impl Backend for Flash {
    fn registration(&self) -> Registration {
        flash_registration()
    }
    fn inspect(&self, c: Context) -> Result<Phase> {
        self.validate(c)?;
        Ok(Phase::Ready)
    }
    fn create(&mut self, c: Context) -> Result<()> {
        c.check(0)?;
        let key = (c.scope, c.sandbox);
        if self.copies.contains_key(&key) {
            return self.validate(c);
        }
        if self.copies.len() >= 2 {
            return Err(Code::ResourceExhausted);
        }
        let mut guest = super::build(SandboxBuilder::from_snapshot(self.template.clone()))
            .map_err(|_| Code::Unavailable)?;
        seed(&mut guest)?;
        self.copies.insert(key, (c, guest));
        Ok(())
    }
    fn exec(&mut self, c: Context, execution: Execution<'_>, limit: usize) -> Result<Output> {
        self.validate(c)?;
        let Execution::Component(name) = execution else {
            return Err(Code::UnsupportedCapability);
        };
        if !(1..=256).contains(&limit) {
            return Err(Code::InvalidArgument);
        }
        let key = (c.scope, c.sandbox);
        let guest = &mut self.copies.get_mut(&key).ok_or(Code::NotFound)?.1;
        let result = invoke(
            guest,
            encode(name)?,
            Duration::from_millis(c.deadline - c.now),
            self.cancelled.clone(),
        )
        .and_then(|data| decode(&data, limit));
        if matches!(
            result,
            Err(Code::Internal | Code::Cancelled | Code::DeadlineExceeded | Code::Unavailable)
        ) {
            self.copies.remove(&key);
        }
        result
    }
    fn rewind(&mut self, c: Context) -> Result<()> {
        self.validate(c)?;
        let key = (c.scope, c.sandbox);
        let (owner, mut guest) = self.copies.remove(&key).ok_or(Code::NotFound)?;
        guest
            .restore(self.template.clone())
            .map_err(|_| Code::IncompatibleTemplate)?;
        seed(&mut guest)?;
        self.copies.insert(key, (owner, guest));
        Ok(())
    }
    fn clone_template(&mut self, c: Context, to: Context) -> Result<()> {
        self.validate(c)?;
        if c.scope != to.scope || c.sandbox == to.sandbox {
            return Err(Code::InvalidArgument);
        }
        if self.copies.contains_key(&(to.scope, to.sandbox)) {
            return Err(Code::Conflict);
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
        match self.validate(c) {
            Err(Code::NotFound) => return Ok(()),
            other => other?,
        }
        self.copies.remove(&(c.scope, c.sandbox));
        Ok(())
    }
}
impl Flash {
    pub fn module(&mut self, c: Context, wasm: &str, arg: i32, limit: usize) -> Result<Output> {
        self.validate(c)?;
        if !(16..=4096).contains(&wasm.len()) || !wasm.len().is_multiple_of(2) || !wasm.is_ascii() {
            return Err(Code::InvalidArgument);
        }
        let mut packet = vec![2];
        packet.extend_from_slice(&arg.to_le_bytes());
        for i in (0..wasm.len()).step_by(2) {
            packet
                .push(u8::from_str_radix(&wasm[i..i + 2], 16).map_err(|_| Code::InvalidArgument)?);
        }
        let guest = &mut self
            .copies
            .get_mut(&(c.scope, c.sandbox))
            .ok_or(Code::NotFound)?
            .1;
        let data = invoke(
            guest,
            packet,
            Duration::from_millis(c.deadline - c.now),
            self.cancelled.clone(),
        )?;
        decode(&data, limit)
    }
    pub fn checkpoint(&mut self, c: Context) -> Result<Vec<u8>> {
        self.validate(c)?;
        let guest = &mut self
            .copies
            .get_mut(&(c.scope, c.sandbox))
            .ok_or(Code::NotFound)?
            .1;
        let snapshot = guest.snapshot().map_err(|e| {
            if std::env::args().len() == 1 {
                eprintln!("synthetic capture {e}")
            }
            Code::IncompatibleTemplate
        })?;
        super::image::pack(&snapshot)
    }
    pub fn resume(&mut self, c: Context, data: &[u8]) -> Result<()> {
        c.check(0)?;
        if !self.copies.is_empty() {
            return Err(Code::Conflict);
        }
        let snapshot = super::image::unpack(data)?;
        let mut guest = super::build(SandboxBuilder::from_snapshot(Arc::new(snapshot)))
            .map_err(|_| Code::IncompatibleTemplate)?;
        let mut seed = vec![0u8; 16];
        getrandom::fill(&mut seed).map_err(|_| Code::Unavailable)?;
        if seed[..8] == [0; 8] || guest.call::<i32>("OrionRefresh", seed).ok() != Some(0) {
            return Err(Code::IncompatibleTemplate);
        }
        self.copies.insert((c.scope, c.sandbox), (c, guest));
        Ok(())
    }
}
