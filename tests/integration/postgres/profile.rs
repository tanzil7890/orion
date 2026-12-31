use orion_domain::*;
use orion_placement::{Node, Requirements, Resources};

pub fn spec() -> SandboxSpec {
    SandboxSpec::new(
        RuntimeProfile::Flash,
        "flash.v2".into(),
        Limits::new(1000, 384).unwrap(),
        vec![Capability::Script, Capability::DurableCheckpoint],
        Labels::new(),
    )
    .unwrap()
}

pub fn script() -> SandboxSpec {
    SandboxSpec::new(
        RuntimeProfile::Flash,
        "flash.v2".into(),
        Limits::new(1000, 384).unwrap(),
        vec![Capability::Script],
        Labels::new(),
    )
    .unwrap()
}

pub fn node(capacity: Resources) -> Node {
    let mut capabilities = orion_runtime_api::flash_registration().capabilities;
    capabilities.insert(Capability::DurableCheckpoint);
    Node {
        id: NodeId::generate(),
        capacity,
        region: "us-east".into(),
        failure_domain: "us-east-a".into(),
        template: "flash.v2".into(),
        template_digest: [3; 32],
        capabilities,
        host_os: "linux".into(),
        architecture: "x86_64".into(),
        kvm: true,
        runtime_version: "0.20.0".into(),
        guest_abi: 2,
        cpu_domain: "cpu1".into(),
        security_baseline: "baseline1".into(),
        isolation_class: "dedicated".into(),
        network_class: "none".into(),
        healthy: true,
        draining: false,
        hints: Default::default(),
    }
}

pub fn needs() -> Requirements {
    Requirements {
        region: "us-east".into(),
        cpu_domain: "cpu1".into(),
        security_baseline: "baseline1".into(),
        isolation_class: "dedicated".into(),
        network_class: "none".into(),
        storage_mib: 4,
        artifact_mib: 1,
        snapshot_node: None,
    }
}
