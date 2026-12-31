//! Pure single-node admission and scoring. The caller authenticates inventory,
//! checks freshness and rechecks capacity under the reservation lock.
mod filter;
mod reservation;
mod score;

pub use filter::{Node, Rejection, Requirements, evaluate};
pub use reservation::{Lease, Resources};
pub use score::{Decision, Factors, Hints};

#[cfg(test)]
mod tests {
    use super::*;
    use orion_domain::{Capability, Labels, Limits, NodeId, RuntimeProfile, SandboxSpec};
    use orion_runtime_api::flash_registration;

    const DEMAND: Resources = Resources {
        cpu_millis: 1000,
        memory_mib: 384,
        disk_mib: 5,
        slots: 1,
    };

    fn fixture() -> (Node, Requirements) {
        let node = Node {
            id: NodeId::generate(),
            capacity: DEMAND,
            region: "east".into(),
            failure_domain: "east-a".into(),
            template: "flash.v2".into(),
            template_digest: [3; 32],
            capabilities: flash_registration().capabilities,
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
            hints: Hints::default(),
        };
        let needs = Requirements {
            region: node.region.clone(),
            cpu_domain: node.cpu_domain.clone(),
            security_baseline: node.security_baseline.clone(),
            isolation_class: node.isolation_class.clone(),
            network_class: node.network_class.clone(),
            storage_mib: 4,
            artifact_mib: 1,
            snapshot_node: None,
        };
        (node, needs)
    }

    fn spec(profile: RuntimeProfile, name: &str, caps: Vec<Capability>) -> SandboxSpec {
        SandboxSpec::new(
            profile,
            name.into(),
            Limits::new(1000, 384).unwrap(),
            caps,
            Labels::new(),
        )
        .unwrap()
    }

    fn admit(node: &Node, needs: &Requirements) -> Result<Decision, Rejection> {
        evaluate(
            node,
            Resources::default(),
            &spec(RuntimeProfile::Auto, "flash.v2", vec![Capability::Script]),
            [3; 32],
            needs,
        )
    }

    #[test]
    fn fixture_matches_pinned_linux_release() {
        let (node, _) = fixture();
        let flash = include_str!("../../../third_party/upstreams.lock")
            .split_once("[flash]\n")
            .unwrap()
            .1
            .split("[flash.host]")
            .next()
            .unwrap();
        let pin = format!("version = \"{}\"", node.runtime_version);
        assert!(flash.lines().any(|line| line == pin));
        assert_eq!(node.validate(), Ok(()));
    }

    #[test]
    fn no_profile_fallback_or_capability_upgrade() {
        use Capability::*;
        use RuntimeProfile::*;
        let (mut node, needs) = fixture();
        let check =
            |node: &Node, spec| evaluate(node, Resources::default(), &spec, [3; 32], &needs);
        assert!(check(&node, spec(Flash, "flash.v2", vec![])).is_ok());
        for (cpu, mem) in [(999, 384), (1000, 383), (2000, 768)] {
            let other = SandboxSpec::new(
                Flash,
                "flash.v2".into(),
                Limits::new(cpu, mem).unwrap(),
                vec![],
                Labels::new(),
            )
            .unwrap();
            assert_eq!(check(&node, other), Err(Rejection::Capability));
        }
        for profile in [Light, Explore] {
            assert_eq!(
                check(&node, spec(profile, "flash.v2", vec![])),
                Err(Rejection::Template)
            );
        }
        for caps in [
            vec![RawTcp],
            vec![NamedVolume, Filesystem],
            vec![Filesystem],
        ] {
            assert_eq!(
                check(&node, spec(Auto, "flash.v2", caps)),
                Err(Rejection::Capability)
            );
        }
        node.capabilities.insert(Filesystem);
        assert!(check(&node, spec(Flash, "flash.v2", vec![Filesystem])).is_ok());
        node.template = "flash.v1".into();
        assert!(node.validate().is_err());
        node.capabilities = flash_registration().capabilities;
        assert!(check(&node, spec(Auto, "flash.v1", vec![])).is_ok());
        assert_eq!(admit(&node, &needs), Err(Rejection::Template));
    }

    #[test]
    fn hints_cannot_bypass_any_hard_constraint() {
        let (mut node, needs) = fixture();
        node.hints.warm_template = true;
        node.hints.idle_runner = true;
        macro_rules! reject {
            ($field:ident, $value:expr, $reason:ident) => {{
                let bad = Node {
                    $field: $value,
                    ..node.clone()
                };
                assert_eq!(
                    admit(&bad, &needs),
                    Err(Rejection::$reason),
                    stringify!($field)
                );
            }};
        }
        reject!(healthy, false, Unhealthy);
        reject!(draining, true, Draining);
        reject!(kvm, false, Platform);
        reject!(host_os, "darwin".into(), Platform);
        reject!(architecture, "arm64".into(), Platform);
        reject!(runtime_version, "latest".into(), Runtime);
        reject!(guest_abi, 1, Runtime);
        reject!(template, "flash.v3".into(), Template);
        reject!(template_digest, [1; 32], Template);
        reject!(capabilities, Default::default(), Capability);
        reject!(region, "west".into(), Region);
        reject!(cpu_domain, "old".into(), CpuDomain);
        reject!(security_baseline, "old".into(), Security);
        reject!(isolation_class, "shared".into(), Isolation);
        reject!(network_class, "proxy".into(), Network);
        node.healthy = false;
        node.draining = true;
        node.kvm = false;
        assert_eq!(node.validate(), Ok(()));
    }

    #[test]
    fn checkpoints_require_the_original_brokered_node() {
        let (mut node, mut needs) = fixture();
        needs.snapshot_node = Some(node.id);
        assert_eq!(admit(&node, &needs), Err(Rejection::Capability));
        node.capabilities.insert(Capability::DurableCheckpoint);
        assert!(admit(&node, &needs).is_ok());
        needs.snapshot_node = Some(NodeId::generate());
        assert_eq!(admit(&node, &needs), Err(Rejection::SnapshotLocality));
    }

    #[test]
    fn reserve_the_whole_request_including_cached_artifacts() {
        let (mut node, needs) = fixture();
        node.hints.cached_image = true;
        assert_eq!(admit(&node, &needs).unwrap().resources, DEMAND);
        let request = spec(RuntimeProfile::Flash, "flash.v2", vec![]);
        let zero = Resources::default();
        for (used, reason) in [
            (
                Resources {
                    cpu_millis: 1,
                    ..zero
                },
                Rejection::Cpu,
            ),
            (
                Resources {
                    memory_mib: 1,
                    ..zero
                },
                Rejection::Memory,
            ),
            (
                Resources {
                    disk_mib: 1,
                    ..zero
                },
                Rejection::Disk,
            ),
            (Resources { slots: 1, ..zero }, Rejection::Slots),
        ] {
            assert_eq!(
                evaluate(&node, used, &request, [3; 32], &needs),
                Err(reason)
            );
        }
    }

    #[test]
    fn invalid_advertisements_and_demands_fail_closed() {
        let (mut node, mut needs) = fixture();
        node.hints.error_rate_pct = 101;
        assert!(node.validate().is_err());
        node.hints = Hints::default();
        node.capabilities.insert(Capability::RawTcp);
        assert_eq!(admit(&node, &needs), Err(Rejection::Capability));
        needs.region.clear();
        assert!(needs.validate().is_err());
        needs.region = "east".into();
        needs.storage_mib = u32::MAX;
        assert_eq!(admit(&node, &needs), Err(Rejection::InvalidRequirements));
    }

    #[test]
    fn ranking_is_repeatable_and_explains_headroom_and_pressure() {
        let (mut node, needs) = fixture();
        let full = admit(&node, &needs).unwrap();
        node.capacity = DEMAND.checked_add(DEMAND).unwrap();
        let free = admit(&node, &needs).unwrap();
        assert_eq!(free.factors.headroom, 100);
        assert!(free.score > full.score);
        node.hints.activation_ms = Some(5);
        node.hints.warm_template = true;
        let warm = admit(&node, &needs).unwrap();
        assert!(warm.score > free.score);
        node.hints.throttled = true;
        node.hints.error_rate_pct = 10;
        let busy = admit(&node, &needs).unwrap();
        assert!(busy.score < warm.score);
        assert_eq!(busy, admit(&node, &needs).unwrap());
    }
}
