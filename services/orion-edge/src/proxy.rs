//! Only a signed, unexpired binding can select an operator-configured node.
use crate::{
    Batch, Binding, Request, Verifier,
    auth::{authorize, now_ms},
    directory::Directory,
    limits::Limits,
    metrics::Metrics,
};
use orion_errors::{Code, Result};
use std::{
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

pub(crate) const CALL: Duration = Duration::from_millis(3500);

/// Connection acquisition and all I/O must be bounded by the transport.
/// Lookup returns a signed directory record, never an endpoint supplied by a client.
pub trait Backend {
    fn lookup(&self, binding: &Binding, metrics: &Metrics) -> Result<String>;
    fn forward(&self, binding: &Binding, request: Request, metrics: &Metrics) -> Result<Batch>;

    // In-process backends have no transport timeout to configure. Both
    // socket adapters carry the same absolute deadline through every I/O.
    fn lookup_until(&self, b: &Binding, metrics: &Metrics, _until: Instant) -> Result<String> {
        self.lookup(b, metrics)
    }
    fn forward_until(
        &self,
        b: &Binding,
        request: Request,
        metrics: &Metrics,
        _until: Instant,
    ) -> Result<Batch> {
        self.forward(b, request, metrics)
    }
}

pub struct Gateway<B> {
    keys: Verifier,
    region: String,
    cache: Mutex<Directory>,
    miss: Mutex<()>,
    limits: Mutex<Limits>,
    drain_until: AtomicU64,
    backend: B,
    pub metrics: Metrics,
}

impl<B: Backend> Gateway<B> {
    pub fn new(keys: Verifier, region: String, backend: B) -> Result<Self> {
        Ok(Self {
            cache: Mutex::new(Directory::new(keys.clone(), region.clone(), 1024)?),
            keys,
            region,
            backend,
            miss: Mutex::new(()),
            limits: Mutex::new(Limits::default()),
            drain_until: AtomicU64::new(u64::MAX),
            metrics: Metrics::default(),
        })
    }
    pub fn apply(&self, signed: String) -> Result<()> {
        self.cache
            .lock()
            .map_err(|_| Code::Unavailable)?
            .apply(signed, now_ms()?)
    }
    /// Refuse starts immediately. Existing streams can finish or reconnect
    /// elsewhere. Repeated drain requests can only shorten the grace period.
    pub fn drain(&self, grace_ms: u64) -> Result<()> {
        if grace_ms > 10_000 {
            return Err(Code::InvalidArgument);
        }
        self.drain_until
            .fetch_min(now_ms()?.saturating_add(grace_ms), Ordering::AcqRel);
        Ok(())
    }
    fn cached(&self, b: &Binding) -> Result<u64> {
        self.cache
            .lock()
            .map_err(|_| Code::Unavailable)?
            .resolve(b, now_ms()?)
    }
    fn resolve(&self, b: &Binding, until: Instant) -> Result<u64> {
        match self.cached(b) {
            Err(Code::NotFound) => {}
            result => return result,
        }
        // One outstanding miss per edge. Do not serialize cache hits or
        // hold a directory lock while fetching the signed record.
        let _permit = self.miss.try_lock().map_err(|_| Code::ResourceExhausted)?;
        match self.cached(b) {
            Err(Code::NotFound) => {}
            result => return result,
        }
        self.metrics.misses.fetch_add(1, Ordering::Relaxed);
        let signed = self.backend.lookup_until(b, &self.metrics, until)?;
        self.apply(signed)?;
        self.cached(b)
    }
    pub fn handle(&self, subject: &str, request: Request) -> Result<Batch> {
        self.handle_until(subject, request, Instant::now() + CALL)
    }
    /// A cold lookup spends the same budget as forwarding. No new dispatch
    /// after the ingress deadline, even if the grant is still valid.
    pub fn handle_until(&self, subject: &str, request: Request, until: Instant) -> Result<Batch> {
        let start = Instant::now();
        let result = self.route(subject, request, until.min(start + CALL));
        self.metrics.total.record(start);
        result
    }
    fn admitting(&self, opening: bool) -> Result<()> {
        let drain = self.drain_until.load(Ordering::Acquire);
        if now_ms()? >= drain || (opening && drain != u64::MAX) {
            return Err(Code::Unavailable);
        }
        Ok(())
    }
    fn route(&self, subject: &str, request: Request, until: Instant) -> Result<Batch> {
        let start = Instant::now();
        let now = now_ms()?;
        let claims = authorize(&self.keys, &self.region, subject, &request.token, now);
        self.metrics.auth.record(start);
        let claims = claims?;
        request.frame.validate()?;
        let opening = request.frame.is_start();
        self.admitting(opening)?;
        self.limits
            .lock()
            .map_err(|_| Code::Unavailable)?
            .admit(&claims, opening, now_ms()?)?;
        let b = &claims.binding;
        let start = Instant::now();
        if start >= until {
            return Err(Code::DeadlineExceeded);
        }
        let resolved = self.resolve(b, until);
        self.metrics.directory.record(start);
        let end = resolved?.min(claims.expires_ms);
        if now_ms()? >= end {
            return Err(Code::DeadlineExceeded);
        }
        // A drain can arrive while fetching a miss.
        self.admitting(opening)?;
        let id = request.frame.exec_id;
        let start = Instant::now();
        if start >= until {
            return Err(Code::DeadlineExceeded);
        }
        let result = self.backend.forward_until(b, request, &self.metrics, until);
        self.metrics.dispatch.record(start);
        let batch = result?;
        if Instant::now() >= until || batch.exec_id != id || batch.version != 1 {
            return Err(Code::OutcomeUnknown);
        }
        // An urgent revocation can arrive while the worker is running.
        self.cached(b)?;
        if now_ms()? >= end {
            return Err(Code::DeadlineExceeded);
        }
        Ok(batch)
    }
}
