use crate::{Decision, Hints, Resources, score};
use orion_domain::{Capability, NodeId, RequiredCapabilities, SandboxSpec};
use orion_errors::Code;
use orion_runtime_api::{Registration, flash_registration};
use serde::{Deserialize, Serialize};

/// Authenticated inventory for a single approved Flash revision. Capacity is
/// allocatable after subtracting host reserves and disk pressure.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub id: NodeId,
    pub capacity: Resources,
    pub region: String,
    pub failure_domain: String,
    pub template: String,
    pub template_digest: [u8; 32],
    pub capabilities: RequiredCapabilities,
    pub host_os: String,
    pub architecture: String,
    pub kvm: bool,
    pub runtime_version: String,
    pub guest_abi: u32,
    pub cpu_domain: String,
    pub security_baseline: String,
    pub isolation_class: String,
    pub network_class: String,
    pub healthy: bool,
    pub draining: bool,
    pub hints: Hints,
}

/// Trusted inputs from residency, policy and artifact admission. A checkpoint
/// can only return to its original node. The broker still verifies the boot,
/// workspace, key and eligibility at restore.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Requirements {
    pub region: String,
    pub cpu_domain: String,
    pub security_baseline: String,
    pub isolation_class: String,
    pub network_class: String,
    pub storage_mib: u32,
    pub artifact_mib: u32,
    pub snapshot_node: Option<NodeId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejection {
    InvalidNode,
    InvalidRequirements,
    Unhealthy,
    Draining,
    Region,
    Platform,
    Runtime,
    Template,
    Capability,
    CpuDomain,
    Security,
    Isolation,
    Network,
    SnapshotLocality,
    Accounting,
    Cpu,
    Memory,
    Disk,
    Slots,
}

impl Rejection {
    pub fn code(self) -> Code {
        match self {
            Self::InvalidNode | Self::InvalidRequirements => Code::InvalidArgument,
            Self::Unhealthy | Self::Draining => Code::Unavailable,
            Self::Region | Self::Security | Self::Isolation => Code::Forbidden,
            Self::Capability | Self::Network | Self::Platform => Code::UnsupportedCapability,
            Self::Runtime | Self::Template | Self::CpuDomain | Self::SnapshotLocality => {
                Code::IncompatibleTemplate
            }
            Self::Accounting | Self::Cpu | Self::Memory | Self::Disk | Self::Slots => {
                Code::ResourceExhausted
            }
        }
    }
}

fn valid_labels<const N: usize>(labels: [&str; N]) -> bool {
    labels.into_iter().all(|s| {
        (1..=128).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
    })
}

impl Requirements {
    fn disk(&self) -> Option<u32> {
        self.storage_mib.checked_add(self.artifact_mib)
    }

    pub fn validate(&self) -> orion_errors::Result<()> {
        if !valid_labels([
            &self.region,
            &self.cpu_domain,
            &self.security_baseline,
            &self.isolation_class,
            &self.network_class,
        ]) || self.artifact_mib == 0
            || self.disk().is_none_or(|disk| disk > i32::MAX as u32)
        {
            return Err(Code::InvalidArgument);
        }
        Ok(())
    }
}

impl Node {
    pub fn validate(&self) -> orion_errors::Result<()> {
        self.registration().map(|_| ()).map_err(Rejection::code)
    }

    fn registration(&self) -> Result<Registration, Rejection> {
        self.capacity
            .validate()
            .map_err(|_| Rejection::InvalidNode)?;
        if !valid_labels([
            &self.region,
            &self.failure_domain,
            &self.cpu_domain,
            &self.security_baseline,
            &self.isolation_class,
            &self.network_class,
        ]) || self.hints.cache_pressure_pct > 100
            || self.hints.error_rate_pct > 100
            || self.template_digest == [0; 32]
        {
            return Err(Rejection::InvalidNode);
        }
        if self.host_os != "linux" || self.architecture != "x86_64" {
            return Err(Rejection::Platform);
        }
        // Mirrors the pinned Linux SDK and shared Flash module ABI.
        if self.runtime_version != "0.20.0" || self.guest_abi != 2 {
            return Err(Rejection::Runtime);
        }
        let mut registration = flash_registration();
        if !registration.capabilities.is_subset(&self.capabilities) {
            return Err(Rejection::Capability);
        }
        if self.template == "flash.v2" {
            registration.template = "flash.v2";
            // The same three optional grants advertised by the Linux broker.
            registration.capabilities.extend([
                Capability::Filesystem,
                Capability::NetworkProxy,
                Capability::DurableCheckpoint,
            ]);
        }
        if self.template != registration.template {
            return Err(Rejection::Template);
        }
        if !self.capabilities.is_subset(&registration.capabilities) {
            return Err(Rejection::Capability);
        }
        if self.network_class == "none" && self.capabilities.contains(&Capability::NetworkProxy) {
            return Err(Rejection::Network);
        }
        registration.capabilities.clone_from(&self.capabilities);
        Ok(registration)
    }
}

/// Evaluate a single candidate with authoritative usage across all tenants.
/// A cached or warm template never discounts the hard disk reservation.
pub fn evaluate(
    node: &Node,
    used: Resources,
    spec: &SandboxSpec,
    digest: [u8; 32],
    needs: &Requirements,
) -> Result<Decision, Rejection> {
    needs
        .validate()
        .map_err(|_| Rejection::InvalidRequirements)?;
    let registration = node.registration()?;
    if !node.healthy {
        return Err(Rejection::Unhealthy);
    }
    if node.draining {
        return Err(Rejection::Draining);
    }
    if !node.kvm {
        return Err(Rejection::Platform);
    }
    if node.region != needs.region {
        return Err(Rejection::Region);
    }
    if node.template_digest != digest {
        return Err(Rejection::Template);
    }
    registration.admit(spec).map_err(|e| match e {
        Code::UnsupportedCapability => Rejection::Capability,
        _ => Rejection::Template,
    })?;
    if (spec.limits().cpu_millis(), spec.limits().memory_mib())
        != orion_runtime_api::FLASH_SLOT_LIMITS
    {
        return Err(Rejection::Capability);
    }
    if node.cpu_domain != needs.cpu_domain {
        return Err(Rejection::CpuDomain);
    }
    if node.security_baseline != needs.security_baseline {
        return Err(Rejection::Security);
    }
    if node.isolation_class != needs.isolation_class {
        return Err(Rejection::Isolation);
    }
    if node.network_class != needs.network_class {
        return Err(Rejection::Network);
    }
    if let Some(id) = needs.snapshot_node {
        if id != node.id {
            return Err(Rejection::SnapshotLocality);
        }
        if !node.capabilities.contains(&Capability::DurableCheckpoint) {
            return Err(Rejection::Capability);
        }
    }
    let resources = Resources {
        cpu_millis: spec.limits().cpu_millis(),
        memory_mib: spec.limits().memory_mib(),
        disk_mib: needs.disk().ok_or(Rejection::InvalidRequirements)?,
        slots: 1,
    };
    let free = node.capacity.reserve(used, resources)?;
    Ok(score::rank(node.hints, node.capacity, free, resources))
}
