//! A caller drives a bounded turn for an authorized project and operation.
//! No node exchange or external side effect occurs under a database lock.
use orion_domain::{Operation, OperationId, RequestId, ResourceVersion, SandboxId, Scope};
use orion_errors::{Code, Result};
use orion_placement::{Lease, Requirements};
use orion_protocol::activation::{Outcome, Signer};
use orion_store::Pool;

/// Implement over a protected, deadline-bounded transport to the assigned
/// node. Reports and receipts are additionally verified against pinned keys.
pub trait Endpoint {
    fn offer(&mut self, scope: Scope, lease: Lease, request: RequestId) -> Result<Vec<u8>>;
    fn deliver(&mut self, signed: &[u8]) -> Result<Vec<u8>>;
}

pub struct Reconciler<'a> {
    pub scheduler: &'a Pool,
    pub control: &'a Signer,
}

impl Reconciler<'_> {
    /// Withdraw the exact enrolled writer before any node I/O. Discovery
    /// and step can resume this work even if the controller exits here.
    pub fn request_stop(
        &self,
        scope: Scope,
        lease: Lease,
        expected: ResourceVersion,
    ) -> Result<()> {
        self.scheduler
            .transaction(scope, |r| r.request_stop(lease, expected).map(drop))
    }

    /// Commit a withdrawal against the existing lease before dispatch.
    /// Keep driving lease.operation. The returned operation tracks capture.
    pub fn request_hibernate(
        &self,
        scope: Scope,
        lease: Lease,
        expected: ResourceVersion,
    ) -> Result<Operation> {
        self.scheduler
            .transaction(scope, |r| r.request_hibernate(lease, expected))
    }

    /// Only the original node can receive this new operation and fence.
    pub fn request_resume(
        &self,
        scope: Scope,
        sandbox: SandboxId,
        expected: ResourceVersion,
    ) -> Result<Operation> {
        self.scheduler
            .transaction(scope, |r| r.request_resume(sandbox, expected))
    }

    /// For new placements, 'needs' must come from admission. Only an enrolled
    /// node is eligible. Ambiguous effects can only be inspected. A
    /// withdrawing lease can be stopped or inspected but never renewed.
    pub fn step(
        &self,
        scope: Scope,
        id: OperationId,
        needs: &Requirements,
        endpoint: &mut impl Endpoint,
    ) -> Result<Outcome> {
        let pool = self.scheduler;
        let lease = pool.transaction(scope, |r| {
            let op = r.operation(id)?;
            if r.get(op.resource_id)?.assigned_node.is_some() {
                r.assignment(id)
            } else {
                Ok(r.reserve_enrolled(id, needs)?.lease)
            }
        })?;
        let request = RequestId::generate();
        let offer = endpoint.offer(scope, lease, request)?;
        let command = pool.transaction(scope, |r| r.prepare_activation(lease, request, &offer))?;
        let response = self
            .control
            .sign(&command)
            .and_then(|signed| endpoint.deliver(&signed));
        match response {
            Ok(bytes) => pool.transaction(scope, |r| r.accept_activation(lease, &bytes)),
            Err(_) => {
                pool.transaction(scope, |r| r.uncertain_activation(&command))?;
                Err(Code::OutcomeUnknown)
            }
        }
    }
}

/// One turn on an already protected, deadline-bounded local socket.
/// No public listener or database credentials are passed to the node.
#[cfg(unix)]
pub struct Peer<'a> {
    pub channel: orion_protocol::Channel,
    pub control: &'a Signer,
}

#[cfg(unix)]
impl Peer<'_> {
    pub fn report(mut self, node: orion_domain::NodeId, challenge: RequestId) -> Result<Vec<u8>> {
        use orion_protocol::activation::Request;
        self.deliver(&self.control.sign(&Request::Heartbeat { node, challenge })?)
    }
}

#[cfg(unix)]
impl Endpoint for Peer<'_> {
    fn offer(&mut self, scope: Scope, lease: Lease, request: RequestId) -> Result<Vec<u8>> {
        use orion_protocol::activation::Request;
        self.deliver(&self.control.sign(&Request::Offer {
            scope,
            lease,
            request,
        })?)
    }
    fn deliver(&mut self, signed: &[u8]) -> Result<Vec<u8>> {
        use orion_protocol::activation::{receive, send};
        send(&mut self.channel, signed)?;
        receive(&mut self.channel)
    }
}
