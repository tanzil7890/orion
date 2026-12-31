//! Single-writer development lifecycle. Hold one lock across admission and commit.
mod idempotency;
mod list;
mod reconcile;
pub use idempotency::IdempotencyKey;
pub use list::Page;
use orion_domain::*;
use orion_errors::{Code, Result};
use orion_runtime_api::Backend;
use orion_state_machine::Lifecycle;
use serde::Serialize;
use std::collections::{HashMap, VecDeque};

pub const SANDBOX_LIMIT: usize = 1024;
pub const OPERATION_LIMIT: usize = 4096;
pub const QUEUE_LIMIT: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Principal {
    pub scope: Scope,
    pub identity: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Sandbox {
    pub spec: SandboxSpec,
    #[serde(flatten)]
    pub lifecycle: Lifecycle,
}
#[derive(Serialize)]
pub enum Mutation {
    Create(SandboxSpec),
    Change {
        target: SandboxId,
        kind: Kind,
        version: ResourceVersion,
    },
}

#[derive(Clone, Copy)]
struct Job {
    scope: Scope,
    op: OperationId,
    generation: Generation,
    fence: Fence,
}
/// In-memory repository and transactional outbox. Capacity is per process.
pub struct Control<B> {
    backend: B,
    resources: HashMap<(Scope, SandboxId), Sandbox>,
    order: Vec<(Scope, SandboxId)>,
    operations: HashMap<(Scope, OperationId), Vec<Operation>>,
    keys: HashMap<IdempotencyKey, ([u8; 32], OperationId)>,
    outbox: VecDeque<Job>,
    cursors: HashMap<uuid::Uuid, list::Cursor>,
}
pub trait ReadStore {
    fn get(&self, scope: Scope, id: SandboxId) -> Result<&Sandbox>;
    fn operation(&self, scope: Scope, id: OperationId) -> Result<&Operation>;
}
impl<B> ReadStore for Control<B> {
    fn get(&self, scope: Scope, id: SandboxId) -> Result<&Sandbox> {
        self.resources.get(&(scope, id)).ok_or(Code::NotFound)
    }
    fn operation(&self, scope: Scope, id: OperationId) -> Result<&Operation> {
        self.operations
            .get(&(scope, id))
            .and_then(|v| v.last())
            .ok_or(Code::NotFound)
    }
}
impl<B: Backend> Control<B> {
    pub fn new(backend: B) -> Self {
        Self {
            backend,
            resources: HashMap::new(),
            operations: HashMap::new(),
            order: vec![],
            keys: HashMap::new(),
            outbox: VecDeque::new(),
            cursors: HashMap::new(),
        }
    }
    pub fn pending(&self) -> usize {
        self.outbox.len()
    }
    /// Called only with a currently authorized principal. Replays precede the
    /// version check so an accepted request can be retried after its effect.
    pub fn submit(
        &mut self,
        principal: Principal,
        key: &str,
        action: Mutation,
        now: u64,
    ) -> Result<Operation> {
        let scope = principal.scope;
        let (key, hash) = IdempotencyKey::for_action(principal, key, &action)?;
        if let Some((prior, id)) = self.keys.get(&key) {
            if *prior != hash {
                return Err(Code::IdempotencyKeyReused);
            }
            return self.operation(scope, *id).cloned();
        }
        let delete = matches!(
            action,
            Mutation::Change {
                kind: Kind::Delete,
                ..
            }
        );
        // Reserve a delete operation for every admitted sandbox.
        if self.outbox.len() >= QUEUE_LIMIT
            || self.operations.len() >= OPERATION_LIMIT - if delete { 0 } else { SANDBOX_LIMIT }
        {
            return Err(Code::ResourceExhausted);
        }
        let (kind, sandbox) = match action {
            Mutation::Create(spec) => {
                self.backend.registration().admit(&spec)?;
                if self.resources.len() >= SANDBOX_LIMIT {
                    return Err(Code::ResourceExhausted);
                }
                (
                    Kind::Create,
                    Sandbox {
                        spec,
                        lifecycle: Lifecycle::new(SandboxId::generate(), now),
                    },
                )
            }
            Mutation::Change {
                target,
                kind,
                version,
            } => {
                let old = self.get(scope, target)?;
                let lifecycle = old.lifecycle.request(kind, version, now)?;
                (
                    kind,
                    Sandbox {
                        spec: old.spec.clone(),
                        lifecycle,
                    },
                )
            }
        };
        let id = sandbox.lifecycle.metadata.id;
        let op = Operation::pending(OperationId::generate(), id, kind, now);
        let job = Job {
            scope,
            op: op.id,
            generation: sandbox.lifecycle.metadata.generation,
            fence: sandbox.lifecycle.fence,
        };
        if kind == Kind::Create {
            self.order.push((scope, id));
        }
        self.resources.insert((scope, id), sandbox);
        self.keys.insert(key, (hash, op.id));
        self.operations.insert((scope, op.id), vec![op.clone()]);
        self.outbox.push_back(job);
        Ok(op)
    }
}
