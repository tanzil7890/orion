//! Node-side admission and replay. The edge has no authority to create
//! workers, change policy or extend a lease. Check even replay-only frames.
use crate::{
    Batch, Binding, Output, Request, Verifier,
    auth::{authorize, now_ms},
    directory::Directory,
    metrics::Metrics,
};
use orion_domain::{NodeId, RequestId};
use orion_errors::{Code, Result};
pub use orion_exec::stream::Sessions;
use sha2::{Digest, Sha256};
use std::{sync::Mutex, time::Instant};

/// The local worker implementation must independently bind the full scoped
/// lease and policy and enforce its absolute expiry for every operation.
pub trait Worker {
    fn remaining_ms(&self, b: &Binding) -> Result<u64>;
    fn run(
        &self,
        b: &Binding,
        id: RequestId,
        component: String,
        limit: usize,
        timeout_ms: u64,
    ) -> Result<Output>;
    fn cancel(&self, b: &Binding, id: RequestId) -> Result<()>;
}

pub struct Node<W> {
    node: NodeId,
    region: String,
    keys: Verifier,
    cache: Mutex<Directory>,
    sessions: Sessions,
    worker: W,
    pub metrics: Metrics,
}

impl<W: Worker> Node<W> {
    pub fn new(node: NodeId, keys: Verifier, region: String, worker: W) -> Result<Self> {
        Self::with_sessions(node, keys, region, worker, Sessions::default())
    }

    /// Replay state never substitutes for admission. Even after recovery
    /// require an independently authenticated, live worker on every frame.
    pub fn with_sessions(
        node: NodeId,
        keys: Verifier,
        region: String,
        worker: W,
        sessions: Sessions,
    ) -> Result<Self> {
        Ok(Self {
            node,
            cache: Mutex::new(Directory::new(keys.clone(), region.clone(), 1024)?),
            region,
            keys,
            sessions,
            worker,
            metrics: Metrics::default(),
        })
    }
    #[cfg(feature = "dev-replay")]
    pub fn reload_replay(&self) -> Result<()> {
        self.sessions.reload()
    }

    #[cfg(feature = "dev-replay")]
    pub fn sweep_replay(&self) -> Result<()> {
        self.sessions.sweep()
    }

    pub fn apply(&self, signed: String) -> Result<()> {
        let now = now_ms()?;
        let update = self.keys.update(&signed, now)?;
        if update.binding.lease.node != self.node {
            return Err(Code::StaleFence);
        }
        self.cache
            .lock()
            .map_err(|_| Code::Unavailable)?
            .apply(signed, now)
    }
    pub fn lookup(&self, b: &Binding) -> Result<String> {
        self.worker.remaining_ms(b)?;
        self.cache
            .lock()
            .map_err(|_| Code::Unavailable)?
            .signed(b, now_ms()?)
    }
    fn budget(&self, b: &Binding, expires: u64) -> Result<u64> {
        if b.lease.node != self.node {
            return Err(Code::StaleFence);
        }
        // Live worker inspection can wait for the active call lock. Re-check
        // time and the latest revocation after that wait before admitting.
        let live = self.worker.remaining_ms(b)?;
        let deadline = self
            .cache
            .lock()
            .map_err(|_| Code::Unavailable)?
            .resolve(b, now_ms()?)?
            .min(expires);
        let remaining = deadline.saturating_sub(now_ms()?).min(live);
        if remaining == 0 {
            return Err(Code::DeadlineExceeded);
        }
        Ok(remaining)
    }
    pub fn handle(&self, subject: &str, request: Request) -> Result<Batch> {
        let start = Instant::now();
        let result = self.execute(subject, request);
        self.metrics.total.record(start);
        result
    }
    fn execute(&self, subject: &str, request: Request) -> Result<Batch> {
        let start = Instant::now();
        let claims = authorize(&self.keys, &self.region, subject, &request.token, now_ms()?);
        self.metrics.auth.record(start);
        let claims = claims?;
        let b = &claims.binding;
        let start = Instant::now();
        let budget = self.budget(b, claims.expires_ms);
        self.metrics.directory.record(start);
        // The session stays on the node across edge replacement. Renewing a
        // token for the same binding does not transfer ownership to a new one.
        let owner = Sha256::digest(
            serde_json::to_vec(&("orion.exec.owner.v1", subject, b)).map_err(|_| Code::Internal)?,
        )
        .into();
        let batch = self.sessions.handle(
            owner,
            request.frame,
            budget?,
            |id, component, limit, timeout| {
                let timeout = timeout.min(self.budget(b, claims.expires_ms)?);
                if timeout < orion_exec::stream::MIN_TIMEOUT_MS {
                    return Err(Code::DeadlineExceeded);
                }
                let start = Instant::now();
                let result = self.worker.run(b, id, component, limit, timeout);
                self.metrics.dispatch.record(start);
                result
            },
            |id| {
                self.budget(b, claims.expires_ms)?;
                self.worker.cancel(b, id)
            },
        )?;
        self.budget(b, claims.expires_ms)?;
        Ok(batch)
    }
}
