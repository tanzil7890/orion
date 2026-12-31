use orion_domain::*;
use orion_errors::{Code, Result};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Lifecycle {
    pub metadata: Metadata,
    pub desired_state: Desired,
    pub status: SandboxStatus,
    #[serde(skip)]
    pub fence: Fence,
}
impl Lifecycle {
    pub fn new(id: SandboxId, now: u64) -> Self {
        Self {
            metadata: Metadata {
                id,
                generation: Generation::FIRST,
                resource_version: ResourceVersion::FIRST,
                created_at: now,
                updated_at: now,
                deleted_at: None,
            },
            desired_state: Desired::Running,
            status: SandboxStatus {
                phase: Phase::Pending,
                observed_generation: None,
                conditions: vec![],
            },
            fence: Fence::FIRST,
        }
    }
    fn changed(&self, now: u64) -> Result<Self> {
        let mut next = self.clone();
        next.metadata.resource_version = self.metadata.resource_version.next()?;
        next.metadata.updated_at = now.max(self.metadata.updated_at);
        Ok(next)
    }
    /// An accepted intent invalidates callbacks for the previous generation.
    pub fn request(&self, kind: Kind, expected: ResourceVersion, now: u64) -> Result<Self> {
        if expected != self.metadata.resource_version {
            return Err(Code::PreconditionFailed);
        }
        let desired = match (kind, self.desired_state, self.status.phase) {
            (Kind::Delete, Desired::Deleted, _) => return Err(Code::Conflict),
            (Kind::Delete, _, _) => Desired::Deleted,
            (Kind::Hibernate, Desired::Running, Phase::Ready) => Desired::Hibernated,
            (Kind::Resume, Desired::Hibernated, Phase::Hibernated) => Desired::Running,
            _ => return Err(Code::Conflict),
        };
        let mut next = self.changed(now)?;
        next.desired_state = desired;
        next.metadata.generation = self.metadata.generation.next()?;
        Ok(next)
    }
    /// Scheduler withdrawal does not introduce a public operation kind.
    /// The original assignment remains charged until the runner stops.
    pub fn request_stop(&self, expected: ResourceVersion, now: u64) -> Result<Self> {
        if expected != self.metadata.resource_version {
            return Err(Code::PreconditionFailed);
        }
        if self.desired_state != Desired::Running
            || self.status.phase != Phase::Ready
            || self.status.observed_generation != Some(self.metadata.generation)
        {
            return Err(Code::Conflict);
        }
        let mut next = self.changed(now)?;
        next.desired_state = Desired::Stopped;
        next.metadata.generation = self.metadata.generation.next()?;
        next.observe(next.metadata.generation, next.fence, Phase::Stopping, now)
    }

    pub fn observe(
        &self,
        generation: Generation,
        fence: Fence,
        to: Phase,
        now: u64,
    ) -> Result<Self> {
        if self.metadata.generation != generation || self.fence != fence {
            return Err(Code::StaleFence);
        }
        if self.status.phase == to && self.status.observed_generation == Some(generation) {
            return Ok(self.clone());
        }
        let valid = match self.desired_state {
            Desired::Deleted => matches!(to, Phase::Deleting | Phase::Deleted),
            Desired::Running => matches!(
                to,
                Phase::Placing
                    | Phase::Starting
                    | Phase::Ready
                    | Phase::Busy
                    | Phase::Resuming
                    | Phase::Failed
            ),
            Desired::Hibernated => {
                matches!(to, Phase::Hibernating | Phase::Hibernated | Phase::Failed)
            }
            Desired::Stopped => matches!(to, Phase::Stopping | Phase::Stopped | Phase::Failed),
        };
        if !valid || !super::legal(self.status.phase, to) {
            return Err(Code::Conflict);
        }
        let mut next = self.changed(now)?;
        next.status = SandboxStatus {
            phase: to,
            observed_generation: Some(generation),
            conditions: vec![],
        };
        if to == Phase::Deleted {
            next.metadata.deleted_at = Some(next.metadata.updated_at)
        }
        Ok(next)
    }
    pub fn fail(&self, generation: Generation, fence: Fence, code: Code, now: u64) -> Result<Self> {
        let mut next = self.observe(generation, fence, Phase::Failed, now)?;
        next.status.conditions = vec![Condition {
            reason: code,
            observed_generation: generation,
            transitioned_at: next.metadata.updated_at,
        }];
        Ok(next)
    }
}
