//! Read and lock the current routing authority. Execution never calls here.
use super::*;

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct RouteWindow {
    pub revision: ResourceVersion,
    pub region: String,
    pub issued_ms: u64,
    pub expires_ms: u64,
}

impl Repository<'_> {
    /// Only the scheduler can attest to a complete, successful, signed
    /// activation. Use the original assignment and inventory guards through
    /// commit. A pending or uncertain command cannot mint routing authority.
    pub fn route_window(&mut self, lease: Lease) -> Result<RouteWindow> {
        let current = self.verify(lease)?;
        let life = current.life;
        if current.op.state != State::Succeeded
            || life.desired_state != Desired::Running
            || life.status.phase != Phase::Ready
            || life.status.observed_generation != Some(lease.generation)
            || life.metadata.generation != lease.generation
        {
            return Err(Code::StaleFence);
        }
        self.live_key(lease.node, true)?;
        // The node starts the budget before dispatch. Allow its maximum
        // two-second round trip and its one-second local stop margin.
        let row = self.tx.query_opt(
            "SELECT n.region, least(l.expires_at - interval '3 seconds', n.valid_until) AS expires_at
             FROM orion.sandbox_leases l
             JOIN orion.placement_nodes n ON n.id=l.node_id
             JOIN orion.sandboxes s ON (s.tenant_id,s.project_id,s.id) =
                (l.tenant_id,l.project_id,l.sandbox_id)
             WHERE l.tenant_id=$1 AND l.project_id=$2 AND l.id=$3
               AND s.assigned_region=n.region AND NOT l.renewal_due
               AND l.pending_challenge IS NULL",
            &[&self.tenant, &self.project, &lease.id],
        ).map_err(database)?.ok_or(Code::StaleFence)?;
        self.guard(&row)?;
        let issued_ms = self.clock()?;
        let expires_ms = self
            .deadline
            .and_then(|d| d.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|d| u64::try_from(d.as_millis()).ok())
            .filter(|&end| end > issued_ms)
            .ok_or(Code::StaleFence)?;
        Ok(RouteWindow {
            region: row.try_get("region").map_err(database)?,
            revision: life.metadata.resource_version,
            issued_ms,
            expires_ms,
        })
    }
}
