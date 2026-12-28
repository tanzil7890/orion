use orion_domain::*;
use orion_errors::{Code, Result};
use serde::{Deserialize, Serialize};

pub const VERSION: u16 = 1;
pub fn negotiate(min: u16, max: u16) -> Result<u16> {
    if !(min..=max).contains(&VERSION) {
        return Err(Code::InvalidArgument);
    }
    Ok(VERSION)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lease {
    pub scope: Scope,
    pub sandbox: SandboxId,
    pub generation: Generation,
    pub fence: Fence,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Artifact {
    DevV1,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Policy {
    DenyAll,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fixture {
    Read,
    Increment,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "snake_case")]
pub enum Command {
    Hello {
        min: u16,
        max: u16,
    },
    Activate {
        lease: Lease,
        limits: Limits,
        artifact: Artifact,
        policy: Policy,
        lease_ms: u32,
    },
    ActivateIsolated {
        lease: Lease,
        profile: crate::Profile,
        expires_ms: u64,
    },
    Exec {
        lease: Lease,
        fixture: Fixture,
    },
    Cancel {
        lease: Lease,
        target: RequestId,
    },
    Terminate {
        lease: Lease,
    },
}
impl Command {
    pub fn lease(&self) -> Option<Lease> {
        match self {
            Self::Hello { .. } => None,
            Self::Activate { lease, .. }
            | Self::ActivateIsolated { lease, .. }
            | Self::Exec { lease, .. }
            | Self::Cancel { lease, .. }
            | Self::Terminate { lease } => Some(*lease),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub version: u16,
    pub id: RequestId,
    pub sequence: u64,
    pub deadline_ms: u32,
    pub command: Command,
}
impl Request {
    pub fn validate(&self, sequence: u64, active: Option<Lease>) -> Result<()> {
        if self.version != VERSION
            || self.sequence != sequence
            || !(1..=2000).contains(&self.deadline_ms)
        {
            return Err(Code::InvalidArgument);
        }
        match &self.command {
            Command::Hello { min, max } if sequence == 0 && active.is_none() => {
                negotiate(*min, *max)?;
                Ok(())
            }
            Command::Activate { lease_ms, .. }
                if sequence == 1 && active.is_none() && (100..=30000).contains(lease_ms) =>
            {
                Ok(())
            }
            Command::ActivateIsolated { profile, .. } if sequence == 1 && active.is_none() => {
                profile.verify()
            }
            Command::Hello { .. } | Command::Activate { .. } | Command::ActivateIsolated { .. } => {
                Err(Code::Conflict)
            }
            _ if active.is_some() && self.command.lease() == active => Ok(()),
            _ => Err(Code::StaleFence),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Accepted,
    Value(u64),
    Rejected(Code),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub version: u16,
    pub id: RequestId,
    pub sequence: u64,
    pub outcome: Outcome,
}
impl Reply {
    pub fn for_request(r: &Request, outcome: Outcome) -> Self {
        Self {
            version: VERSION,
            id: r.id,
            sequence: r.sequence,
            outcome,
        }
    }
    pub fn correlate(self, r: &Request) -> Result<Outcome> {
        if self.version != VERSION || self.id != r.id || self.sequence != r.sequence {
            return Err(Code::OutcomeUnknown);
        }
        Ok(self.outcome)
    }
}
