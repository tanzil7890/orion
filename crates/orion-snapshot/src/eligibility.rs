use crate::Capture;
use orion_artifacts::Digest;
use orion_domain::{Fence, Generation, SandboxId, Scope, SnapshotId};
use orion_errors::{Code, Result};
use std::time::Instant;
use zeroize::Zeroizing;

pub(crate) const WORKSPACE_LIMIT: usize = 32 * 1024;

pub(crate) fn check_time(end: Instant) -> Result<()> {
    if Instant::now() >= end {
        return Err(Code::DeadlineExceeded);
    }
    Ok(())
}

/// Built from an authenticated live session and host configuration. The
/// checkpoint itself cannot select a tenant, host, policy or generation.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct CheckpointContext {
    pub scope: Scope,
    pub sandbox_id: SandboxId,
    pub generation: Generation,
    pub fence: Fence,
    pub template_digest: Digest,
    pub policy_digest: Digest,
    pub eligibility_digest: Digest,
    pub cpu_compatibility_domain: Digest,
}

impl CheckpointContext {
    fn capture(self, snapshot_id: SnapshotId) -> Capture {
        Capture {
            scope: self.scope,
            snapshot_id,
            sandbox_id: self.sandbox_id,
            lineage: self.sandbox_id,
            generation: self.generation,
            fence: self.fence,
            template_digest: self.template_digest,
            policy_digest: self.policy_digest,
            eligibility_digest: self.eligibility_digest,
            cpu_compatibility_domain: self.cpu_compatibility_domain,
        }
    }

    /// Hibernate and resume each consume exactly one lifecycle generation.
    pub(crate) fn source(mut self, id: SnapshotId) -> Result<Capture> {
        let previous = self
            .generation
            .get()
            .checked_sub(2)
            .ok_or(Code::StaleFence)?;
        self.generation = Generation::new(previous).map_err(|_| Code::StaleFence)?;
        Ok(self.capture(id))
    }
}

/// Non-cloneable capture token. The broker holds the exclusive lineage and
/// mount locks and has drained synchronous calls before requesting the image.
pub struct SafePoint {
    pub(crate) capture: Capture,
    pub(crate) workspace: Zeroizing<Vec<u8>>,
    pub(crate) deadline: Instant,
}

impl SafePoint {
    pub fn acquire(
        context: CheckpointContext,
        workspace: Vec<u8>,
        deadline: Instant,
    ) -> Result<Self> {
        let workspace = Zeroizing::new(workspace);
        check_time(deadline)?;
        context.generation.next()?.next()?;
        if !(1..=WORKSPACE_LIMIT).contains(&workspace.len()) {
            return Err(Code::InvalidArgument);
        }
        Ok(Self {
            capture: context.capture(SnapshotId::generate()),
            workspace,
            deadline,
        })
    }
}
