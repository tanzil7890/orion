use crate::*;
use orion_errors::{Code, Result};
use serde::Serialize;
use std::collections::BTreeMap;

pub type Labels = BTreeMap<String, String>;
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SandboxSpec {
    profile: RuntimeProfile,
    image_or_template_ref: String,
    resource_limits: Limits,
    required_capabilities: RequiredCapabilities,
    labels: Labels,
}
impl SandboxSpec {
    pub fn new(
        profile: RuntimeProfile,
        template: String,
        resource_limits: Limits,
        required: Vec<Capability>,
        labels: Labels,
    ) -> Result<Self> {
        use Capability::*;
        let count = required.len();
        let caps: RequiredCapabilities = required.into_iter().collect();
        let valid_label = |s: &str| {
            !s.is_empty()
                && s.len() <= 63
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
        };
        if !valid_label(&template)
            || !template.contains(".v")
            || labels.len() > 16
            || labels
                .iter()
                .any(|(k, v)| !valid_label(k) || !valid_label(v))
            || count != caps.len()
            || caps.contains(&Pty) && !caps.contains(&Process)
            || caps.contains(&NamedVolume) && !caps.contains(&Filesystem)
        {
            return Err(Code::InvalidArgument);
        }
        Ok(Self {
            profile,
            image_or_template_ref: template,
            resource_limits,
            required_capabilities: caps,
            labels,
        })
    }
    pub fn profile(&self) -> RuntimeProfile {
        self.profile
    }
    pub fn limits(&self) -> &Limits {
        &self.resource_limits
    }
    pub fn template(&self) -> &str {
        &self.image_or_template_ref
    }
    pub fn required(&self) -> &RequiredCapabilities {
        &self.required_capabilities
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Desired {
    Running,
    Hibernated,
    Stopped,
    Deleted,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Pending,
    Placing,
    Starting,
    Ready,
    Busy,
    Hibernating,
    Hibernated,
    Resuming,
    Stopping,
    Stopped,
    Failed,
    Deleting,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Metadata {
    pub id: SandboxId,
    pub generation: Generation,
    pub resource_version: ResourceVersion,
    pub created_at: u64,
    pub updated_at: u64,
    pub deleted_at: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Condition {
    pub reason: Code,
    pub observed_generation: Generation,
    pub transitioned_at: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SandboxStatus {
    pub phase: Phase,
    pub observed_generation: Option<Generation>,
    pub conditions: Vec<Condition>,
}
