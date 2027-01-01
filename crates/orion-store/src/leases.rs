//! The scheduler changes ownership. Node observations must present the
//! complete current grant. A delivery token never grants writer authority.
use crate::{
    Repository, Sandbox, database,
    models::{self, uuid},
    repository::counter,
};
use orion_domain::*;
use orion_errors::{Code, Result};
use orion_placement::{Decision, Requirements, Resources};
use orion_state_machine::{Event, Lifecycle};
use postgres::Row;
use uuid::Uuid;

pub use orion_placement::Lease;
mod activation;
mod checkpoint;
mod route;
pub use route::RouteWindow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reservation {
    pub lease: Lease,
    /// Database time, for inspection only. This is not a runner deadline.
    pub expires_ms: u64,
    pub decision: Decision,
}

const ASSIGN: &str = "UPDATE orion.sandboxes
    SET assigned_node_id=$4,assigned_region=$5,runtime_backend=2,assignment_generation=generation,
        fencing_token=$6,resource_version=resource_version+1,updated_at=greatest(updated_at,clock_timestamp())
    WHERE tenant_id=$1 AND project_id=$2 AND id=$3 AND generation=$7 AND fencing_token=$8
      AND assigned_node_id IS NULL AND deleted_at IS NULL";
const TRANSFER: &str = "UPDATE orion.sandbox_operations
    SET fencing_token=$4 WHERE tenant_id=$1 AND project_id=$2 AND id=$3
      AND state=1 AND generation=$5 AND fencing_token=$6";
const ISSUE: &str = "INSERT INTO orion.sandbox_leases
    (tenant_id,project_id,id,operation_id,sandbox_id,node_id,generation,fencing_token,
     cpu_millis,memory_mib,disk_mib,stored,expires_at)
    SELECT $1,$2,$3,$4,$5,n.id,$7,$8,$9,$10,$11,$12,
           least(n.valid_until,clock_timestamp()+interval '30 seconds')
    FROM orion.placement_nodes n WHERE n.id=$6 AND n.valid_until>clock_timestamp()
    RETURNING floor(extract(epoch FROM expires_at)*1000)::bigint, expires_at";
const LOOKUP: &str = "SELECT id,node_id,generation,fencing_token,cpu_millis,memory_mib,disk_mib,stored,
    expires_at, expires_at>clock_timestamp() AS live, expires_at+interval '5 seconds'<=clock_timestamp() AS reclaimable
    FROM orion.sandbox_leases WHERE tenant_id=$1 AND project_id=$2 AND sandbox_id=$3
    AND operation_id=$4 AND released_at IS NULL FOR UPDATE";

fn expiry(row: Row) -> Result<u64> {
    row.try_get::<_, i64>(0)
        .map_err(database)?
        .try_into()
        .map_err(|_| Code::Internal)
}

enum Disk {
    Release,
    Retain,
    Checkpoint([u8; 32]),
}

struct Current {
    stored: bool,
    lease: Lease,
    life: Lifecycle,
    row: Row,
    op: Operation,
}

impl Repository<'_> {
    fn require_scheduler(&self) -> Result<()> {
        if self.scheduler {
            Ok(())
        } else {
            Err(Code::Forbidden)
        }
    }

    // Keep the ORIGINAL database deadline across renewal. All grants read
    // here are locked through commit. The host clock is never consulted.
    fn guard(&mut self, row: &Row) -> Result<()> {
        let until: std::time::SystemTime = row.try_get("expires_at").map_err(database)?;
        self.deadline = Some(self.deadline.map_or(until, |prior| prior.min(until)));
        Ok(())
    }

    pub(crate) fn check_deadlines(&mut self) -> Result<()> {
        let Some(deadline) = self.deadline else {
            return Ok(());
        };
        let ok: bool = self
            .tx
            .query_one("SELECT $1::timestamptz>clock_timestamp()", &[&deadline])
            .map_err(database)?
            .try_get(0)
            .map_err(database)?;
        if !ok {
            return Err(Code::StaleFence);
        }
        Ok(())
    }

    /// Manual reservations never acquire storage or checkpoint authority.
    pub fn reserve(&mut self, id: OperationId, needs: &Requirements) -> Result<Reservation> {
        self.place(id, needs, false)
    }

    /// Signed control requires a node with a pinned key.
    pub fn reserve_enrolled(
        &mut self,
        id: OperationId,
        needs: &Requirements,
    ) -> Result<Reservation> {
        self.place(id, needs, true)
    }

    fn place(
        &mut self,
        id: OperationId,
        needs: &Requirements,
        enrolled: bool,
    ) -> Result<Reservation> {
        self.change(|r| {
            r.require_scheduler()?;
            let (sandbox, row) = r.lock_current(id)?;
            let op = models::operation(&row)?;
            let life = &sandbox.lifecycle;
            let stored = enrolled
                && sandbox
                    .spec
                    .required()
                    .contains(&Capability::DurableCheckpoint);
            let required_phase = match op.kind {
                Kind::Create => Phase::Pending,
                Kind::Resume if stored => Phase::Resuming,
                _ => return Err(Code::UnsupportedCapability),
            };
            if needs.snapshot_node.is_some()
                || (stored
                    && (needs.network_class != "none"
                        || needs.storage_mib < orion_protocol::activation::STORED_DISK_MIB - 1
                        || sandbox.spec.template() != "flash.v2"))
            {
                return Err(Code::UnsupportedCapability);
            }
            if op.state != State::Pending
                || life.status.phase != required_phase
                || life.desired_state != Desired::Running
                || sandbox.assigned_node.is_some()
            {
                return Err(Code::Conflict);
            }
            if !Self::authorized(life, &row, &op)? {
                return Err(Code::StaleFence);
            }
            let mut placement = needs.clone();
            if op.kind == Kind::Resume {
                placement.snapshot_node = Some(r.transfer_disk(life, needs)?);
            } else if stored
                && (life.metadata.generation != Generation::FIRST || life.fence != Fence::FIRST)
            {
                return Err(Code::StaleFence);
            }
            let (node, decision) = r.take_capacity(&sandbox, &placement, enrolled)?;
            let lease = Lease {
                id: Uuid::new_v4(),
                operation: id,
                sandbox: op.resource_id,
                node: node.id,
                generation: life.metadata.generation,
                fence: life.fence.next()?,
                resources: decision.resources,
            };
            let expires_ms = r.issue(lease, life.fence, &node.region, stored)?;
            Ok(Reservation {
                lease,
                expires_ms,
                decision,
            })
        })
    }

    fn issue(&mut self, l: Lease, old: Fence, region: &str, stored: bool) -> Result<u64> {
        let generation = counter(l.generation.get())?;
        let fence = counter(l.fence.get())?;
        let prior = counter(old.get())?;
        let node = uuid(l.node)?;
        let op = uuid(l.operation)?;
        let sandbox = uuid(l.sandbox)?;
        if self
            .tx
            .execute(
                ASSIGN,
                &[
                    &self.tenant,
                    &self.project,
                    &sandbox,
                    &node,
                    &region,
                    &fence,
                    &generation,
                    &prior,
                ],
            )
            .map_err(database)?
            != 1
            || self
                .tx
                .execute(
                    TRANSFER,
                    &[
                        &self.tenant,
                        &self.project,
                        &op,
                        &fence,
                        &generation,
                        &prior,
                    ],
                )
                .map_err(database)?
                != 1
        {
            return Err(Code::StaleFence);
        }
        let qty = l.resources;
        let row = self
            .tx
            .query_opt(
                ISSUE,
                &[
                    &self.tenant,
                    &self.project,
                    &l.id,
                    &op,
                    &sandbox,
                    &node,
                    &generation,
                    &fence,
                    &i64::from(qty.cpu_millis),
                    &i64::from(qty.memory_mib),
                    &i64::from(qty.disk_mib),
                    &stored,
                ],
            )
            .map_err(database)?
            .ok_or(Code::Unavailable)?;
        self.guard(&row)?;
        expiry(row)
    }

    fn current(&mut self, id: OperationId, expired: bool) -> Result<Current> {
        self.require_scheduler()?;
        let (
            Sandbox {
                lifecycle: life,
                assigned_node,
                assignment_generation,
                ..
            },
            row,
        ) = self.lock_current(id)?;
        let op = models::operation(&row)?;
        let node = assigned_node.ok_or(Code::StaleFence)?;
        let generation = assignment_generation.ok_or(Code::StaleFence)?;
        if !matches!(op.kind, Kind::Create | Kind::Resume)
            || (life.desired_state != Desired::Running && op.state != State::Succeeded)
        {
            return Err(Code::StaleFence);
        }
        if !Self::authorized_generation(&life, &row, &op, generation)? {
            return Err(Code::StaleFence);
        }
        let grant = self
            .tx
            .query_opt(
                LOOKUP,
                &[
                    &self.tenant,
                    &self.project,
                    &uuid(op.resource_id)?,
                    &uuid(id)?,
                ],
            )
            .map_err(database)?
            .ok_or(Code::StaleFence)?;
        let number = |field: &str| grant.try_get::<_, i64>(field).map_err(database);
        if grant.try_get::<_, Uuid>("node_id").map_err(database)? != uuid(node)?
            || number("generation")? != counter(generation.get())?
            || number("fencing_token")? != counter(life.fence.get())?
            || !grant
                .try_get::<_, bool>(if expired { "reclaimable" } else { "live" })
                .map_err(database)?
        {
            return Err(Code::StaleFence);
        }
        let qty = |field: &str| number(field)?.try_into().map_err(|_| Code::Internal);
        let lease = Lease {
            id: grant.try_get("id").map_err(database)?,
            operation: id,
            sandbox: op.resource_id,
            node,
            generation,
            fence: life.fence,
            resources: Resources {
                cpu_millis: qty("cpu_millis")?,
                memory_mib: qty("memory_mib")?,
                disk_mib: qty("disk_mib")?,
                slots: 1,
            },
        };
        if !expired {
            self.guard(&grant)?;
        }
        Ok(Current {
            stored: grant.try_get("stored").map_err(database)?,
            lease,
            life,
            row,
            op,
        })
    }

    fn verify(&mut self, lease: Lease) -> Result<Current> {
        let current = self.current(lease.operation, false)?;
        if current.lease != lease {
            return Err(Code::StaleFence);
        }
        Ok(current)
    }

    /// Inspect a live assignment following a lost commit acknowledgment.
    pub fn assignment(&mut self, id: OperationId) -> Result<Lease> {
        Ok(self.current(id, false)?.lease)
    }

    // A caller with the grant alone cannot bypass signed activation.
    fn manual(&mut self, lease: Lease) -> Result<Current> {
        let c = self.verify(lease)?;
        if c.stored || c.life.desired_state != Desired::Running {
            return Err(Code::Forbidden);
        }
        if self
            .tx
            .query_opt(
                "SELECT id FROM orion.placement_nodes WHERE id=$1 AND node_key IS NULL FOR UPDATE",
                &[&uuid(lease.node)?],
            )
            .map_err(database)?
            .is_none()
        {
            return Err(Code::Forbidden);
        }
        Ok(c)
    }

    /// Renew from database time without changing generation, version or fence.
    pub fn renew(&mut self, lease: Lease) -> Result<u64> {
        self.change(|r| {
            let c = r.manual(lease)?;
            if c.op.error.is_some() || matches!(c.op.state, State::Failed | State::Cancelled) {
                return Err(Code::Conflict);
            }
            let row =
                r.tx.query_opt(
                    "UPDATE orion.sandbox_leases l
                SET expires_at=least(n.valid_until,clock_timestamp()+interval '30 seconds')
                FROM orion.placement_nodes n WHERE l.tenant_id=$1 AND l.project_id=$2 AND l.id=$3
                  AND n.id=l.node_id AND n.valid_until>clock_timestamp() AND n.healthy
                  AND (NOT n.draining OR $4)
                  AND l.expires_at>clock_timestamp() AND l.released_at IS NULL
                RETURNING floor(extract(epoch FROM l.expires_at)*1000)::bigint,l.expires_at",
                    &[
                        &r.tenant,
                        &r.project,
                        &lease.id,
                        &(c.op.state != State::Pending),
                    ],
                )
                .map_err(database)?
                .ok_or(Code::StaleFence)?;
            r.guard(&row)?;
            expiry(row)
        })
    }

    pub fn observe_leased(&mut self, lease: Lease, phase: Phase, now: u64) -> Result<Lifecycle> {
        self.change(|r| {
            let c = r.manual(lease)?;
            // A terminal failure needs a confirmed outcome and atomic
            // capacity release, never a standalone phase report.
            if c.op.state != State::Running || c.op.error.is_some() || phase == Phase::Failed {
                return Err(Code::Conflict);
            }
            let next = c.life.observe(lease.generation, lease.fence, phase, now)?;
            if next != c.life {
                r.save(&c.life, &next)?;
            }
            Ok(next)
        })
    }

    /// Failure means the trusted caller confirmed activation stopped. An
    /// uncertain outcome stays running and charged until inspected or expired.
    pub fn advance_leased(&mut self, lease: Lease, event: Event, now: u64) -> Result<Operation> {
        self.change(|r| {
            let c = r.manual(lease)?;
            if event == Event::Dispatch {
                // A drain can start after reservation. Serialize admission
                // against operator changes before recording dispatch.
                r.tx.query_opt(
                    "SELECT id FROM orion.placement_nodes
                    WHERE id=$1 AND healthy AND NOT draining AND valid_until>clock_timestamp()
                    FOR UPDATE",
                    &[&uuid(lease.node)?],
                )
                .map_err(database)?
                .ok_or(Code::Unavailable)?;
            }
            let next = r.apply(&c.life, &c.row, event, now)?;
            if matches!(next.state, State::Failed | State::Cancelled) {
                if let Some(error) = next.error {
                    r.mark_failed(&c, error, now)?;
                }
                r.retire(lease, Disk::Release)?;
            }
            Ok(next)
        })
    }

    fn mark_failed(&mut self, c: &Current, error: Code, now: u64) -> Result<()> {
        if c.life.status.phase != Phase::Failed {
            let failed = c
                .life
                .fail(c.life.metadata.generation, c.lease.fence, error, now)?;
            self.save(&c.life, &failed)?;
        }
        Ok(())
    }

    /// Return an unused reservation. A running writer cannot be released
    /// merely by presenting a lease, even when cancellation was requested.
    pub fn release(&mut self, lease: Lease) -> Result<()> {
        self.change(|r| {
            let c = r.verify(lease)?;
            if c.stored || c.op.state != State::Pending {
                return Err(Code::Conflict);
            }
            r.retire(lease, Disk::Release)
        })
    }

    /// Find one expired grant after restart. The unlocked search preserves
    /// sandbox-first locking. Reap rechecks the current grant under lock.
    pub fn reap_one(&mut self) -> Result<Option<OperationId>> {
        self.require_scheduler()?;
        let Some(row) = self
            .tx
            .query_opt(
                "SELECT operation_id FROM orion.sandbox_leases
            WHERE tenant_id=$1 AND project_id=$2 AND released_at IS NULL
            AND expires_at <= statement_timestamp()-interval '5 seconds'
            ORDER BY expires_at,id LIMIT 1",
                &[&self.tenant, &self.project],
            )
            .map_err(database)?
        else {
            return Ok(None);
        };
        let id: Uuid = row.try_get(0).map_err(database)?;
        let op = format!("op_{id}").parse().map_err(|_| Code::Internal)?;
        self.reap(op)?;
        Ok(Some(op))
    }

    /// Reclaim one scoped assignment only after expiry plus the safety margin.
    /// Never turn an uncertain activation into a fresh pending command.
    pub fn reap(&mut self, id: OperationId) -> Result<()> {
        self.change(|r| {
            let c = r.current(id, true)?;
            let now = expiry(
                r.tx.query_one(
                    "SELECT floor(extract(epoch FROM clock_timestamp())*1000)::bigint",
                    &[],
                )
                .map_err(database)?,
            )?;
            if c.op.state == State::Running && c.op.error.is_none() {
                r.apply(&c.life, &c.row, Event::Uncertain, now)?;
            }
            // A higher fence cannot silently replay a one-use assignment.
            if c.stored && c.op.state == State::Pending {
                r.apply(&c.life, &c.row, Event::Cancel, now)?;
            }
            if c.life.desired_state == Desired::Hibernated {
                r.capture_event(&c.life, Event::Uncertain, now)?;
            }
            if c.op.state != State::Pending || c.stored {
                r.mark_failed(&c, Code::DeadlineExceeded, now)?;
            }
            let hold = c.stored && !(c.op.kind == Kind::Create && c.op.state == State::Pending);
            r.retire(c.lease, if hold { Disk::Retain } else { Disk::Release })
        })
    }

    fn retire(&mut self, l: Lease, disk: Disk) -> Result<()> {
        let node = uuid(l.node)?;
        let qty = l.resources;
        let retain = !matches!(disk, Disk::Release);
        let checkpoint = match &disk {
            Disk::Checkpoint(digest) => Some(&digest[..]),
            _ => None,
        };
        let released = self
            .tx
            .execute(
                "UPDATE orion.sandbox_leases SET released_at=clock_timestamp(),
               retained_disk=$4,checkpoint=$5,pending_challenge=NULL,pending_until=NULL,renewal_due=false
            WHERE tenant_id=$1 AND project_id=$2 AND id=$3 AND released_at IS NULL",
                &[&self.tenant, &self.project, &l.id,&retain,&checkpoint],
            )
            .map_err(database)?;
        let freed = self
            .tx
            .execute(
                "UPDATE orion.placement_nodes SET used_cpu=used_cpu-$2,
            used_memory=used_memory-$3,used_disk=used_disk-$4,used_slots=used_slots-1
            WHERE id=$1 AND used_slots>0 AND used_cpu>=$2 AND used_memory>=$3 AND used_disk>=$4",
                &[
                    &node,
                    &i64::from(qty.cpu_millis),
                    &i64::from(qty.memory_mib),
                    &if retain {
                        0i64
                    } else {
                        i64::from(qty.disk_mib)
                    },
                ],
            )
            .map_err(database)?;
        let cleared=self.tx.execute("UPDATE orion.sandboxes SET assigned_node_id=NULL,assigned_region=NULL,
            runtime_backend=NULL, resource_version=resource_version+1,updated_at=greatest(updated_at,clock_timestamp())
            WHERE tenant_id=$1 AND project_id=$2 AND id=$3 AND assigned_node_id=$4 AND fencing_token=$5",
            &[&self.tenant,&self.project,&uuid(l.sandbox)?,&node,&counter(l.fence.get())?]).map_err(database)?;
        if (released, freed, cleared) != (1, 1, 1) {
            return Err(Code::Internal);
        }
        Ok(())
    }
}
