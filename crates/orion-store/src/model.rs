//! Explicitly modeled development lifecycle. The only effect is a state
//! transition in PostgreSQL. Never advance a runtime-backed assignment here.
use crate::{Repository, Sandbox, database, models};
use orion_application::{Mutation, OPERATION_LIMIT, Principal, QUEUE_LIMIT, SANDBOX_LIMIT};
use orion_domain::*;
use orion_errors::{Code, Result};
use orion_runtime_api::Backend;
use orion_runtime_fake::Fake;
use orion_state_machine::Event;
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub fn digest() -> [u8; 32] {
    Sha256::digest(b"orion:dev.v1:metadata-model:v1").into()
}

// The same scope, template and ownership rules govern quotas, event
// delivery and recovery. Include prior operations for audit and accounting.
pub(crate) const OPERATIONS: &str = "FROM orion.sandboxes s
    JOIN orion.sandbox_operations o ON
       (o.tenant_id,o.project_id,o.sandbox_id,o.fencing_token)
       =(s.tenant_id,s.project_id,s.id,s.fencing_token)
    WHERE s.tenant_id=$1 AND s.project_id=$2 AND s.template_digest=$3
       AND s.runtime_profile=1 AND s.spec->>'image_or_template_ref'='dev.v1'
       AND s.assigned_node_id IS NULL AND s.assignment_generation IS NULL
       AND s.fencing_token=1";

pub(crate) fn check(item: &Sandbox) -> Result<()> {
    if item.assigned_node.is_some()
        || item.assignment_generation.is_some()
        || item.template_digest != digest()
        || item.lifecycle.fence != Fence::FIRST
        || Fake::default().registration().admit(&item.spec).is_err()
    {
        return Err(Code::NotFound);
    }
    Ok(())
}

impl Repository<'_> {
    pub fn model_get(&mut self, id: SandboxId) -> Result<orion_application::Sandbox> {
        let item = self.get(id)?;
        check(&item)?;
        Ok(orion_application::Sandbox {
            spec: item.spec,
            lifecycle: item.lifecycle,
        })
    }

    pub fn model_operation(&mut self, id: OperationId) -> Result<Operation> {
        let op = self.operation(id)?;
        self.model_get(op.resource_id)?;
        Ok(op)
    }

    pub fn submit_model(
        &mut self,
        principal: Principal,
        key: &str,
        action: &Mutation,
        now: u64,
    ) -> Result<Operation> {
        self.change(|r| {
            if r.scheduler {
                return Err(Code::Forbidden);
            }
            let template = match action {
                Mutation::Create(spec) => {
                    Fake::default().registration().admit(spec)?;
                    Some(digest())
                }
                Mutation::Change { target, .. } => {
                    r.model_get(*target)?;
                    None
                }
            };
            // Serialize quota checks within the project, including competing
            // control processes. Replays remain available at the limits.
            r.tx.query_one(
                "SELECT pg_advisory_xact_lock(hashtextextended($1::uuid::text, 27))",
                &[&r.project],
            )
            .map_err(database)?;
            let (op, fresh) = r.admit(principal, key, action, template, now)?;
            r.model_get(op.resource_id)?;
            if fresh {
                let limit = if op.kind == Kind::Delete {
                    OPERATION_LIMIT
                } else {
                    OPERATION_LIMIT - SANDBOX_LIMIT
                };
                // One row beyond the hard limit proves exhaustion. Never
                // count another runtime's backlog against the model.
                let counts =
                    r.tx.query_one(
                        &format!(
                            "SELECT count(*) FILTER (WHERE kind=1), count(*),
                            count(*) FILTER (WHERE state IN (1,2))
                        FROM (SELECT o.kind,o.state {OPERATIONS} LIMIT $4) AS admitted"
                        ),
                        &[&r.tenant, &r.project, &&digest()[..], &(limit as i64 + 1)],
                    )
                    .map_err(database)?;
                for (column, max) in [SANDBOX_LIMIT, limit, QUEUE_LIMIT].into_iter().enumerate() {
                    if counts.try_get::<_, i64>(column).map_err(database)? > max as i64 {
                        return Err(Code::ResourceExhausted);
                    }
                }
            }
            Ok(op)
        })
    }

    /// Commit at most one phase. A restart scans current intents, including
    /// already dispatched ones. A live assignment or unknown effect is never
    /// interpreted as a model. Lock in the same order as a competing delete.
    pub fn model_step(&mut self, now: u64) -> Result<bool> {
        self.change(|r| {
            if r.scheduler {
                return Err(Code::Forbidden);
            }
            let candidate =
                r.tx.query_opt(
                    &format!(
                        "SELECT o.id {OPERATIONS}
                       AND o.generation=s.generation AND o.state IN (1,2) AND o.error_code IS NULL
                     ORDER BY o.created_at,o.id LIMIT 1 FOR UPDATE OF s SKIP LOCKED"
                    ),
                    &[&r.tenant, &r.project, &&digest()[..]],
                )
                .map_err(database)?;
            let Some(row) = candidate else {
                return Ok(false);
            };
            let raw: Uuid = row.try_get(0).map_err(database)?;
            let id = format!("op_{raw}").parse().map_err(|_| Code::Internal)?;
            let (item, row) = r.lock_current(id)?;
            check(&item)?;
            let op = models::operation(&row)?;
            let life = item.lifecycle;
            if !Self::authorized(&life, &row, &op)? || op.error.is_some() || op.state.terminal() {
                return Ok(false);
            }
            use Phase::*;
            let (phase, done) = match (op.kind, op.state, life.status.phase) {
                (Kind::Create, State::Pending, Pending) => (Placing, false),
                (Kind::Create, State::Running, Placing) => (Starting, false),
                (Kind::Create, State::Running, Starting) => (Ready, true),
                (Kind::Hibernate, State::Pending, Ready) => (Hibernating, false),
                (Kind::Hibernate, State::Running, Hibernating) => (Hibernated, true),
                (Kind::Resume, State::Pending, Hibernated) => (Resuming, false),
                (Kind::Resume, State::Running, Resuming) => (Ready, true),
                (Kind::Delete, State::Pending, _) => (Deleting, false),
                (Kind::Delete, State::Running, Deleting) => (Deleted, true),
                _ => return Err(Code::Conflict),
            };
            let next = life.observe(life.metadata.generation, life.fence, phase, now)?;
            r.save(&life, &next)?;
            if op.state == State::Pending {
                r.apply(&next, &row, Event::Dispatch, now)?;
            } else if done {
                r.apply(&next, &row, Event::Success, now)?;
            }
            Ok(true)
        })
    }
}
