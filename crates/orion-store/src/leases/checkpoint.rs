//! The database holds a checkpoint identity, never checkpoint bytes or
//! broker keys. A released source lease keeps its disk charge until the
//! matching resume reservation takes over in the same transaction.
use super::*;

impl Repository<'_> {
    /// Withdraw the old grant, invalidate outstanding receipts and journal
    /// the separate capture operation. Only the old grant can be inspected.
    pub fn request_hibernate(
        &mut self,
        lease: Lease,
        expected: ResourceVersion,
    ) -> Result<Operation> {
        self.change(|r| {
            let c = r.verify(lease)?;
            if !c.stored {
                return Err(Code::UnsupportedCapability);
            }
            if c.op.state != State::Succeeded
                || c.life.status.observed_generation != Some(lease.generation)
            {
                return Err(Code::Conflict);
            }
            let now = r.clock()?;
            let desired = c.life.request(Kind::Hibernate, expected, now)?;
            let next = desired.observe(
                desired.metadata.generation,
                lease.fence,
                Phase::Hibernating,
                now,
            )?;
            r.clear_ticket(lease)?;
            r.save(&c.life, &next)?;
            r.pending(OperationId::generate(), &next, Kind::Hibernate)
        })
    }

    /// The writer operation remains successful. Only the capture operation
    /// receives the result for the next generation.
    pub(super) fn capture_event(
        &mut self,
        life: &Lifecycle,
        event: Event,
        now: u64,
    ) -> Result<Operation> {
        let id: Uuid = self
            .tx
            .query_opt(
                "SELECT id FROM orion.sandbox_operations WHERE tenant_id=$1 AND project_id=$2
             AND sandbox_id=$3 AND generation=$4 AND fencing_token=$5 AND kind=2 AND state IN (1,2)",
                &[
                    &self.tenant,
                    &self.project,
                    &uuid(life.metadata.id)?,
                    &counter(life.metadata.generation.get())?,
                    &counter(life.fence.get())?,
                ],
            )
            .map_err(database)?
            .ok_or(Code::StaleFence)?
            .try_get(0)
            .map_err(database)?;
        let row = self.lock_operation(format!("op_{id}").parse().map_err(|_| Code::Internal)?)?;
        let op = models::operation(&row)?;
        match (op.state, event) {
            // Only expiry can reach this branch before a command was
            // recorded. There was no external effect to resolve.
            (State::Pending, Event::Uncertain) => self.apply(life, &row, Event::Cancel, now),
            // After inspection confirms the old writer is still active,
            // retry withdrawal without recording a second dispatch.
            (State::Running, Event::Dispatch) => Ok(op),
            (_, Event::Uncertain) if op.error == Some(Code::OutcomeUnknown) => Ok(op),
            _ => self.apply(life, &row, event, now),
        }
    }

    /// No external caller can choose the checkpoint, node, generation or
    /// fencing token. A failed or ambiguous withdrawal has no such evidence.
    pub fn request_resume(
        &mut self,
        id: SandboxId,
        expected: ResourceVersion,
    ) -> Result<Operation> {
        self.change(|r| {
            r.require_scheduler()?;
            let sandbox = r.lock_sandbox(id)?;
            let life = sandbox.lifecycle;
            let now = r.clock()?;
            let desired = life.request(Kind::Resume, expected, now)?;
            if sandbox.assigned_node.is_some()
                || sandbox.assignment_generation.map(Generation::next).transpose()? != Some(life.metadata.generation)
                || life.status.observed_generation != Some(life.metadata.generation)
            {
                return Err(Code::StaleFence);
            }
            r.tx.query_opt(
                "SELECT l.id FROM orion.sandbox_leases l
                 JOIN orion.sandbox_operations o USING (tenant_id,project_id,sandbox_id,fencing_token)
                 WHERE l.tenant_id=$1 AND l.project_id=$2 AND l.sandbox_id=$3
                   AND o.generation=$4 AND l.generation=$4-1 AND l.fencing_token=$5
                   AND l.retained_disk AND l.checkpoint IS NOT NULL AND o.kind=2 AND o.state=3
                 FOR UPDATE OF l",
                &[&r.tenant, &r.project, &uuid(id)?, &counter(life.metadata.generation.get())?,
                  &counter(life.fence.get())?],
            ).map_err(database)?.ok_or(Code::StaleFence)?;
            let next = desired.observe(desired.metadata.generation, desired.fence, Phase::Resuming, now)?;
            r.save(&life, &next)?;
            r.pending(OperationId::generate(), &next, Kind::Resume)
        })
    }

    /// Credit only this writer's disk under the same global inventory lock
    /// used by take_capacity. Failure rolls both updates back together.
    pub(super) fn transfer_disk(
        &mut self,
        life: &Lifecycle,
        needs: &Requirements,
    ) -> Result<NodeId> {
        needs.validate()?;
        let disk = i64::from(needs.storage_mib) + i64::from(needs.artifact_mib);
        let node: Uuid = self
            .tx
            .query_opt(
                "UPDATE orion.sandbox_leases SET retained_disk=false
             WHERE tenant_id=$1 AND project_id=$2 AND sandbox_id=$3 AND generation=$4::bigint-2
               AND fencing_token=$5 AND disk_mib=$6 AND retained_disk AND checkpoint IS NOT NULL
             RETURNING node_id",
                &[
                    &self.tenant,
                    &self.project,
                    &uuid(life.metadata.id)?,
                    &counter(life.metadata.generation.get())?,
                    &counter(life.fence.get())?,
                    &disk,
                ],
            )
            .map_err(database)?
            .ok_or(Code::StaleFence)?
            .try_get(0)
            .map_err(database)?;
        if self.tx.execute(
            "UPDATE orion.placement_nodes SET used_disk=used_disk-$2 WHERE id=$1 AND used_disk>=$2",
            &[&node, &disk],
        ).map_err(database)? != 1 {
            return Err(Code::Internal);
        }
        format!("nod_{node}").parse().map_err(|_| Code::Internal)
    }

    /// Reconstruct a pending resume after controller loss. Dispatch commits
    /// exactly once. Later attempts are inspection only.
    pub(super) fn checkpoint(&mut self, lease: Lease) -> Result<[u8; 32]> {
        let digest: Vec<u8> = self
            .tx
            .query_opt(
                "SELECT checkpoint FROM orion.sandbox_leases
             WHERE tenant_id=$1 AND project_id=$2 AND sandbox_id=$3 AND node_id=$4
               AND generation=$5::bigint-2 AND fencing_token=$6::bigint-1 AND disk_mib=$7
               AND NOT retained_disk AND checkpoint IS NOT NULL",
                &[
                    &self.tenant,
                    &self.project,
                    &uuid(lease.sandbox)?,
                    &uuid(lease.node)?,
                    &counter(lease.generation.get())?,
                    &counter(lease.fence.get())?,
                    &i64::from(lease.resources.disk_mib),
                ],
            )
            .map_err(database)?
            .ok_or(Code::StaleFence)?
            .try_get(0)
            .map_err(database)?;
        digest.try_into().map_err(|_| Code::Internal)
    }
}
