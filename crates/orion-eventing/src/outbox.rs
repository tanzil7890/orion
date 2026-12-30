use orion_domain::{OperationId, Scope};
use orion_errors::Result;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Topic {
    Audit,
    Reconcile,
}

/// The event identity stays stable across delivery attempts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub id: Uuid,
    pub scope: Scope,
    pub operation: OperationId,
    pub version: u64,
    pub topic: Topic,
}

/// The token belongs to one claim and changes on redelivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Claim {
    pub event: Event,
    pub token: Uuid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Applied,
    Duplicate,
    Superseded,
}

pub trait Outbox {
    /// Commit the claim and release all row locks before returning.
    fn claim(&self, scope: Scope) -> Result<Option<Claim>>;

    /// Verify the current claim. Atomically deduplicate by event identity
    /// and aggregate version with the consumer's durable effect.
    fn consume(&self, claim: Claim) -> Result<Delivery>;

    /// Only the matching claim may acknowledge a completed delivery.
    fn acknowledge(&self, claim: Claim) -> Result<()>;
}
