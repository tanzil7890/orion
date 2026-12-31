//! Runs only in the disposable Linux node service after the HTTP suite.
#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("Linux KVM worker and signed capability broker required");
    std::process::exit(1)
}

#[cfg(target_os = "linux")]
fn main() {
    linux::run().expect("signed Flash lease qualification");
}

#[cfg(target_os = "linux")]
mod linux {
    use orion_domain::*;
    use orion_errors::{Code, Result};
    use orion_node::{
        activation::Agent,
        flash::{Action as Call, LiveRunner, LiveSessions},
    };
    use orion_placement::{Lease, Node, Resources};
    use orion_protocol::{activation::*, flash::Hello};
    use std::{
        fs,
        os::unix::fs::DirBuilderExt,
        path::Path,
        thread,
        time::{Duration, Instant},
    };

    struct Control {
        key: Signer,
        peer: [u8; 32],
        scope: Scope,
        agent: Agent<LiveRunner>,
        sessions: LiveSessions,
    }

    impl Control {
        fn ready(&mut self) -> Result<()> {
            let until = Instant::now() + Duration::from_secs(10);
            while self.sessions.capacity() != 1 {
                if Instant::now() >= until {
                    return Err(Code::Unavailable);
                }
                thread::sleep(Duration::from_millis(25));
            }
            let challenge = RequestId::generate();
            let report = self
                .agent
                .report(challenge, |_| self.sessions.capacity() == 1)?;
            let report = verify::<Report>(self.peer, &report)?;
            assert!(report.node.healthy && report.challenge == challenge);
            Ok(())
        }

        fn command(&mut self, lease: Lease, action: Action, budget_ms: u64) -> Result<Outcome> {
            let request = RequestId::generate();
            let offer = self.agent.offer(self.scope, lease, request)?;
            let offer = verify::<Offer>(self.peer, &offer)?;
            assert_eq!(
                (offer.scope, offer.lease, offer.request),
                (self.scope, lease, request)
            );
            let command = Command {
                lease,
                scope: self.scope,
                action,
                budget_ms,
                challenge: offer.challenge,
                ticket: RequestId::generate(),
                digest: Hello::current().template_digest(),
            };
            let signed = self.key.sign(&command)?;
            let bytes = self.agent.apply(&signed)?;
            let receipt = verify::<Receipt>(self.peer, &bytes)?;
            assert_eq!(receipt.command, command);
            assert_eq!(self.agent.apply(&signed), Err(Code::StaleFence));
            Ok(receipt.outcome)
        }

        fn exec(&self, scope: Scope, lease: Lease, component: &str) -> Result<String> {
            let action = Call::Exec {
                component: component.to_owned(),
                limit: 64,
            };
            let reply = self
                .sessions
                .dispatch(scope, lease, RequestId::generate(), action, 500)?;
            assert_eq!(reply.exit_code, 0);
            Ok(reply.stdout)
        }
    }

    pub fn run() -> Result<()> {
        use rustix::process::{Signal, getpid, kill_process};
        let root = Path::new("/run/orion-flash/journal");
        fs::DirBuilder::new().mode(0o700).create(root).unwrap();
        let scope = Scope {
            org: OrganizationId::generate(),
            project: std::env::args().nth(1).unwrap().parse()?,
        };
        let resources = Resources {
            cpu_millis: 1000,
            memory_mib: 384,
            disk_mib: 2,
            slots: 1,
        };
        let id = NodeId::generate();
        let node = Node {
            id,
            capacity: resources,
            region: "local".into(),
            failure_domain: "local-a".into(),
            template: "flash.v2".into(),
            template_digest: Hello::current().template_digest(),
            capabilities: orion_runtime_api::flash_registration().capabilities,
            host_os: "linux".into(),
            architecture: "x86_64".into(),
            kvm: true,
            runtime_version: "0.20.0".into(),
            guest_abi: 2,
            cpu_domain: "local".into(),
            security_baseline: "apparmor".into(),
            isolation_class: "dedicated".into(),
            network_class: "none".into(),
            healthy: true,
            draining: false,
            hints: Default::default(),
        };
        let lease = || Lease {
            id: uuid::Uuid::new_v4(),
            resources,
            operation: OperationId::generate(),
            sandbox: SandboxId::generate(),
            node: id,
            generation: Generation::FIRST,
            fence: Fence::FIRST.next().unwrap(),
        };
        let key = Signer::generate()?;
        let signer = Signer::generate()?;
        let peer = signer.public();
        let (agent, sessions) = LiveRunner::bind(root, scope, node, key.public(), signer)?;
        let mut control = Control {
            key,
            peer,
            scope,
            agent,
            sessions,
        };
        control.ready()?;
        let first = lease();
        assert_eq!(control.command(first, Action::Start, 7000)?, Outcome::Ready);
        assert_eq!(control.exec(scope, first, "increment")?, "1");
        let original = control.exec(scope, first, "identity")?;
        let wrong_scope = Scope {
            org: OrganizationId::generate(),
            ..scope
        };
        assert_eq!(
            control.exec(wrong_scope, first, "read"),
            Err(Code::Forbidden)
        );
        for stale in [
            Lease {
                id: uuid::Uuid::new_v4(),
                ..first
            },
            Lease {
                fence: first.fence.next()?,
                ..first
            },
            Lease {
                operation: OperationId::generate(),
                ..first
            },
        ] {
            assert_eq!(
                control.exec(scope, stale, "increment"),
                Err(Code::StaleFence)
            );
        }
        assert_eq!(
            control.command(first, Action::Renew, 15000)?,
            Outcome::Ready
        );
        // The original stop was issued for at most six seconds.
        thread::sleep(Duration::from_millis(6300));
        assert_eq!(
            control.command(first, Action::Inspect, 15000)?,
            Outcome::Ready
        );
        assert_eq!(control.exec(scope, first, "identity")?, original);
        assert_eq!(control.exec(scope, first, "read")?, "1");
        assert_eq!(
            control.command(first, Action::Stop, 7000)?,
            Outcome::Stopped
        );
        assert_eq!(
            control.command(first, Action::Renew, 15000),
            Err(Code::StaleFence)
        );
        assert_eq!(control.exec(scope, first, "read"), Err(Code::Unavailable));
        eprintln!("PASS KVM signed renewal, retained guest, stale fences and signed stop");

        control.ready()?;
        let second = lease();
        assert_eq!(
            control.command(second, Action::Start, 7000)?,
            Outcome::Ready
        );
        assert_ne!(control.exec(scope, second, "identity")?, original);
        assert_eq!(control.exec(scope, second, "read")?, "0");
        // The Python supervisor checks that the worker exits and systemd
        // changes its PID while the entire agent process is stopped.
        eprintln!("ORION_LEASE_PAUSE");
        kill_process(getpid(), Signal::STOP).unwrap();
        control.ready()?;
        assert_eq!(control.exec(scope, second, "read"), Err(Code::Unavailable));
        assert_eq!(
            control.command(second, Action::Inspect, 15000)?,
            Outcome::Stopped
        );
        assert_eq!(
            control.command(second, Action::Renew, 15000),
            Err(Code::StaleFence)
        );
        let replacement = Lease {
            sandbox: second.sandbox,
            generation: second.generation.next()?,
            fence: second.fence.next()?,
            ..lease()
        };
        assert_eq!(
            control.command(replacement, Action::Start, 15000)?,
            Outcome::Ready
        );
        assert_eq!(
            control.command(second, Action::Stop, 7000),
            Err(Code::StaleFence)
        );
        assert_eq!(
            control.exec(scope, second, "increment"),
            Err(Code::StaleFence)
        );
        assert_eq!(control.exec(scope, replacement, "read")?, "0");
        eprintln!("PASS KVM independent expiry, pidfd exit proof and fenced replacement");

        // Restart the broker while this exact assignment is live. A broken
        // proof stream must never lead to a successful lease extension.
        eprintln!("ORION_BROKER_PAUSE");
        kill_process(getpid(), Signal::STOP).unwrap();
        assert_eq!(
            control.command(replacement, Action::Renew, 15000)?,
            Outcome::Unknown
        );
        control.ready()?;
        assert_eq!(
            control.command(replacement, Action::Inspect, 15000)?,
            Outcome::Stopped
        );
        eprintln!("PASS KVM broker loss refused renewal and retired the exact worker");
        Ok(())
    }
}
