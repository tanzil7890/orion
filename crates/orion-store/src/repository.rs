use crate::{
    database,
    models::{self, Sandbox, uuid},
};
use orion_domain::*;
use orion_errors::{Code, Result};
use orion_state_machine::{Event, Lifecycle, advance};
use postgres::{Row, Transaction};
use uuid::Uuid;

pub(crate) const SANDBOX: &str = "SELECT list_position,id,spec,status,desired_state,phase,generation,observed_generation,
    resource_version,fencing_token,runtime_profile,template_digest,assigned_node_id,assignment_generation,
    (extract(epoch FROM created_at)*1000)::bigint AS created_ms,
    (extract(epoch FROM updated_at)*1000)::bigint AS updated_ms,
    (extract(epoch FROM deleted_at)*1000)::bigint AS deleted_ms
    FROM orion.sandboxes WHERE tenant_id=$1 AND project_id=$2";
const OPERATION_COLUMNS: &str =
    "SELECT id,sandbox_id,kind,state,error_code,generation,fencing_token,
    (extract(epoch FROM created_at)*1000)::bigint AS created_ms,
    (extract(epoch FROM updated_at)*1000)::bigint AS updated_ms
    FROM orion.sandbox_operations WHERE tenant_id=$1 AND project_id=$2";

const INSERT_SANDBOX: &str = "INSERT INTO orion.sandboxes
    (tenant_id,project_id,id,spec,status,desired_state,phase,generation,observed_generation,
    resource_version,fencing_token,runtime_profile,template_digest,created_at,updated_at)
    VALUES ($1,$2,$3,$4,$5,$6,$7,1,0,1,1,$8,$9,
    'epoch'::timestamptz+$10::bigint*interval '1 millisecond',
    'epoch'::timestamptz+$10::bigint*interval '1 millisecond')";
const PENDING: &str = "INSERT INTO orion.sandbox_operations
    (tenant_id,project_id,id,sandbox_id,generation,fencing_token,kind,state,created_at,updated_at)
    VALUES ($1,$2,$3,$4,$5,$6,$7,$8,
    'epoch'::timestamptz+$9::bigint*interval '1 millisecond',
    'epoch'::timestamptz+$9::bigint*interval '1 millisecond')";
const UPDATE_SANDBOX: &str = "UPDATE orion.sandboxes SET
    status=$4,desired_state=$5,phase=$6,generation=$7,observed_generation=$8,
    resource_version=$9,updated_at='epoch'::timestamptz+$10::bigint*interval '1 millisecond',
    deleted_at='epoch'::timestamptz+$11::bigint*interval '1 millisecond'
    WHERE tenant_id=$1 AND project_id=$2 AND id=$3
    AND resource_version=$12 AND generation=$13 AND fencing_token=$14";
const UPDATE_OPERATION: &str = "UPDATE orion.sandbox_operations
    SET state=$4,error_code=$5,updated_at='epoch'::timestamptz+$6::bigint*interval '1 millisecond'
    WHERE tenant_id=$1 AND project_id=$2 AND id=$3 AND state=$7 AND generation=$8 AND fencing_token=$9";

pub(crate) fn counter(n: u64) -> Result<i64> {
    n.try_into().map_err(|_| Code::ResourceExhausted)
}
fn millis(n: u64) -> Result<i64> {
    // Through 9999-12-31 UTC. Reject overflow before writing either record.
    if n > 253_402_300_799_999 {
        return Err(Code::InvalidArgument);
    }
    Ok(n as i64)
}

/// Only the scoped transaction constructor can produce a repository.
pub struct Repository<'a> {
    pub(crate) tx: Transaction<'a>,
    pub(crate) failure: Option<Code>,
    pub(crate) tenant: Uuid,
    pub(crate) project: Uuid,
    pub(crate) scheduler: bool,
    pub(crate) deadline: Option<std::time::SystemTime>,
}

impl<'a> Repository<'a> {
    pub(crate) fn new(tx: Transaction<'a>, tenant: Uuid, project: Uuid, scheduler: bool) -> Self {
        Self {
            tx,
            failure: None,
            tenant,
            project,
            scheduler,
            deadline: None,
        }
    }
    // A caller catching a failed multi-statement mutation cannot accidentally
    // commit an earlier part of that mutation.
    pub(crate) fn change<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if let Some(code) = self.failure {
            return Err(code);
        }
        let result = f(self);
        if let Err(code) = &result {
            self.failure = Some(*code);
        }
        result
    }

    fn row(&mut self, query: &str, id: Uuid, lock: bool) -> Result<Row> {
        let suffix = if lock { " FOR UPDATE" } else { "" };
        let sql = format!("{query} AND id=$3{suffix}");
        self.tx
            .query_opt(&sql, &[&self.tenant, &self.project, &id])
            .map_err(database)?
            .ok_or(Code::NotFound)
    }
    pub(crate) fn lock_sandbox(&mut self, id: SandboxId) -> Result<Sandbox> {
        models::sandbox(&self.row(SANDBOX, uuid(id)?, true)?)
    }

    pub fn get(&mut self, id: SandboxId) -> Result<Sandbox> {
        models::sandbox(&self.row(SANDBOX, uuid(id)?, false)?)
    }
    pub fn operation(&mut self, id: OperationId) -> Result<Operation> {
        models::operation(&self.row(OPERATION_COLUMNS, uuid(id)?, false)?)
    }

    pub(crate) fn lock_operation(&mut self, id: OperationId) -> Result<Row> {
        self.row(OPERATION_COLUMNS, uuid(id)?, true)
    }

    /// Persist an already admitted template and return the pollable operation.
    /// The digest comes from the trusted resolver, never from a template label.
    pub fn create(
        &mut self,
        spec: &SandboxSpec,
        template_digest: [u8; 32],
        now: u64,
    ) -> Result<Operation> {
        self.change(|repo| repo.insert(OperationId::generate(), spec, template_digest, now))
    }

    pub(crate) fn insert(
        &mut self,
        operation: OperationId,
        spec: &SandboxSpec,
        template_digest: [u8; 32],
        now: u64,
    ) -> Result<Operation> {
        let initial = Lifecycle::new(SandboxId::generate(), now);
        let created = millis(now)?;
        let inserted = self
            .tx
            .execute(
                INSERT_SANDBOX,
                &[
                    &self.tenant,
                    &self.project,
                    &uuid(initial.metadata.id)?,
                    &serde_json::to_value(spec).map_err(|_| Code::Internal)?,
                    &serde_json::to_value(&initial.status).map_err(|_| Code::Internal)?,
                    &models::desired(initial.desired_state),
                    &models::phase(initial.status.phase),
                    &models::profile(spec.profile()),
                    &&template_digest[..],
                    &created,
                ],
            )
            .map_err(database)?;
        if inserted != 1 {
            return Err(Code::Internal);
        }
        self.pending(operation, &initial, Kind::Create)
    }

    pub(crate) fn pending(
        &mut self,
        id: OperationId,
        life: &Lifecycle,
        kind: Kind,
    ) -> Result<Operation> {
        let op = Operation::pending(id, life.metadata.id, kind, life.metadata.updated_at);
        let inserted = self
            .tx
            .execute(
                PENDING,
                &[
                    &self.tenant,
                    &self.project,
                    &uuid(op.id)?,
                    &uuid(op.resource_id)?,
                    &counter(life.metadata.generation.get())?,
                    &counter(life.fence.get())?,
                    &models::kind(kind),
                    &models::state(op.state),
                    &millis(op.created_at)?,
                ],
            )
            .map_err(database)?;
        if inserted != 1 {
            return Err(Code::Internal);
        }
        self.record_initial(&op)?;
        Ok(op)
    }

    pub fn request(
        &mut self,
        id: SandboxId,
        kind: Kind,
        expected: ResourceVersion,
        now: u64,
    ) -> Result<Operation> {
        self.request_with_id(OperationId::generate(), id, kind, expected, now)
    }

    pub(crate) fn request_with_id(
        &mut self,
        operation: OperationId,
        id: SandboxId,
        kind: Kind,
        expected: ResourceVersion,
        now: u64,
    ) -> Result<Operation> {
        let sandbox = self.lock_sandbox(id)?;
        // Managed work cannot be driven through the unleased lifecycle.
        // Only a confirmed stop can admit a metadata deletion request.
        if sandbox.assigned_node.is_some()
            || (sandbox.assignment_generation.is_some()
                && !(kind == Kind::Delete && sandbox.lifecycle.status.phase == Phase::Stopped))
        {
            return Err(Code::Conflict);
        }
        let current = sandbox.lifecycle;
        let next = current.request(kind, expected, now)?;
        self.change(|repo| {
            // A delete can preempt a pending create. An already dispatched
            // effect must be inspected before retiring its authority.
            let prior = repo
                .tx
                .query_opt(
                    &format!(
                        "{OPERATION_COLUMNS} AND sandbox_id=$3 AND generation=$4
                 AND state IN ($5,$6) FOR UPDATE"
                    ),
                    &[
                        &repo.tenant,
                        &repo.project,
                        &uuid(id)?,
                        &counter(current.metadata.generation.get())?,
                        &models::state(State::Pending),
                        &models::state(State::Running),
                    ],
                )
                .map_err(database)?;
            if let Some(row) = prior {
                let op = models::operation(&row)?;
                if op.state == State::Running {
                    return Err(Code::Conflict);
                }
                repo.apply(&current, &row, Event::Cancel, now)?;
            }
            repo.save(&current, &next)?;
            repo.pending(operation, &next, kind)
        })
    }

    pub fn observe(
        &mut self,
        id: SandboxId,
        generation: Generation,
        fence: Fence,
        phase: Phase,
        now: u64,
    ) -> Result<Lifecycle> {
        let sandbox = self.lock_sandbox(id)?;
        if sandbox.assigned_node.is_some() || sandbox.assignment_generation.is_some() {
            return Err(Code::StaleFence);
        }
        let current = sandbox.lifecycle;
        let next = current.observe(generation, fence, phase, now)?;
        if next != current {
            self.save(&current, &next)?
        }
        Ok(next)
    }

    pub(crate) fn save(&mut self, old: &Lifecycle, next: &Lifecycle) -> Result<()> {
        let meta = &next.metadata;
        let changed = self
            .tx
            .execute(
                UPDATE_SANDBOX,
                &[
                    &self.tenant,
                    &self.project,
                    &uuid(meta.id)?,
                    &serde_json::to_value(&next.status).map_err(|_| Code::Internal)?,
                    &models::desired(next.desired_state),
                    &models::phase(next.status.phase),
                    &counter(meta.generation.get())?,
                    &counter(next.status.observed_generation.map_or(0, Generation::get))?,
                    &counter(meta.resource_version.get())?,
                    &millis(meta.updated_at)?,
                    &meta.deleted_at.map(millis).transpose()?,
                    &counter(old.metadata.resource_version.get())?,
                    &counter(old.metadata.generation.get())?,
                    &counter(old.fence.get())?,
                ],
            )
            .map_err(database)?;
        if changed != 1 {
            return Err(Code::PreconditionFailed);
        }
        Ok(())
    }

    pub(crate) fn lock_current(&mut self, id: OperationId) -> Result<(Sandbox, Row)> {
        // Lock sandbox first, including when two transactions touch both tables.
        let sandbox = self.operation(id)?.resource_id;
        let current = self.lock_sandbox(sandbox)?;
        let row = self.lock_operation(id)?;
        Ok((current, row))
    }

    pub fn advance(&mut self, id: OperationId, event: Event, now: u64) -> Result<Operation> {
        let (current, row) = self.lock_current(id)?;
        if current.assigned_node.is_some() || current.assignment_generation.is_some() {
            return Err(Code::StaleFence);
        }
        self.change(|repo| repo.apply(&current.lifecycle, &row, event, now))
    }

    pub(crate) fn authorized(current: &Lifecycle, row: &Row, op: &Operation) -> Result<bool> {
        Self::authorized_generation(current, row, op, current.metadata.generation)
    }

    pub(crate) fn authorized_generation(
        current: &Lifecycle,
        row: &Row,
        op: &Operation,
        generation: Generation,
    ) -> Result<bool> {
        Ok(op.resource_id == current.metadata.id
            && row.try_get::<_, i64>("generation").map_err(database)? == counter(generation.get())?
            && row.try_get::<_, i64>("fencing_token").map_err(database)?
                == counter(current.fence.get())?)
    }

    pub(crate) fn apply(
        &mut self,
        current: &Lifecycle,
        row: &Row,
        event: Event,
        now: u64,
    ) -> Result<Operation> {
        let op = models::operation(row)?;
        if !Self::authorized(current, row, &op)? {
            return Err(Code::StaleFence);
        }
        let next = advance(&op, event, now)?;
        if event == Event::Success {
            let target = match op.kind {
                Kind::Create | Kind::Resume => Phase::Ready,
                Kind::Hibernate => Phase::Hibernated,
                Kind::Delete => Phase::Deleted,
            };
            if current.status.phase != target
                || current.status.observed_generation != Some(current.metadata.generation)
            {
                return Err(Code::Conflict);
            }
        }
        let changed = self
            .tx
            .execute(
                UPDATE_OPERATION,
                &[
                    &self.tenant,
                    &self.project,
                    &uuid(op.id)?,
                    &models::state(next.state),
                    &next.error.map(models::code).transpose()?,
                    &millis(next.updated_at)?,
                    &models::state(op.state),
                    &counter(current.metadata.generation.get())?,
                    &counter(current.fence.get())?,
                ],
            )
            .map_err(database)?;
        if changed != 1 {
            return Err(Code::Conflict);
        }
        self.record_transition(&op, &next, event)?;
        Ok(next)
    }
}
