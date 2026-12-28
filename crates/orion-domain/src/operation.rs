use crate::*;
use orion_errors::Code;
use serde::Serialize;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[serde(rename = "sandbox.create")]
    Create,
    #[serde(rename = "sandbox.hibernate")]
    Hibernate,
    #[serde(rename = "sandbox.resume")]
    Resume,
    #[serde(rename = "sandbox.delete")]
    Delete,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Pending,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}
impl State {
    pub fn terminal(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Cancelled)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Operation {
    pub id: OperationId,
    pub resource_id: SandboxId,
    pub kind: Kind,
    pub state: State,
    pub error: Option<Code>,
    pub created_at: u64,
    pub updated_at: u64,
}
impl Operation {
    pub fn pending(id: OperationId, resource_id: SandboxId, kind: Kind, now: u64) -> Self {
        Self {
            id,
            resource_id,
            kind,
            state: State::Pending,
            error: None,
            created_at: now,
            updated_at: now,
        }
    }
}
