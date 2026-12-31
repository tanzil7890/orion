//! Deterministic runner observations, with no VM or work executed by the host.
mod persistence;
mod stored;
use super::*;
use orion_domain::*;
use orion_placement::Resources;
use std::{fs, os::unix::fs::PermissionsExt};
use tempfile::TempDir;
use uuid::Uuid;

struct Probe {
    status: Status,
    starts: u32,
    renewals: u32,
    disconnected: bool,
}

impl Runner for Probe {
    fn start(&mut self, _: &Command, stop: Deadline) -> Result<Status> {
        self.starts += 1;
        self.status = Status::Ready(stop);
        if self.disconnected {
            Err(Code::OutcomeUnknown)
        } else {
            Ok(self.status)
        }
    }

    fn inspect(&mut self, _: &Command) -> Result<Status> {
        if self.disconnected {
            Err(Code::Unavailable)
        } else {
            Ok(self.status)
        }
    }

    fn renew(&mut self, _: &Command, stop: Deadline) -> Result<Status> {
        self.renewals += 1;
        self.status = Status::Ready(stop);
        Ok(self.status)
    }
    fn stop(&mut self, _: &Command) -> Result<Status> {
        if self.disconnected {
            return Err(Code::OutcomeUnknown);
        }
        self.status = Status::Stopped;
        Ok(self.status)
    }
    fn hibernate(&mut self, _: &Command) -> Result<Status> {
        if self.disconnected {
            return Err(Code::OutcomeUnknown);
        }
        if matches!(self.status, Status::Ready(_)) {
            self.status = Status::Hibernated {
                checkpoint: stored::DIGEST,
            };
        }
        Ok(self.status)
    }
}

struct Fixture {
    root: TempDir,
    control: Signer,
    agent: Agent<Probe>,
    scope: Scope,
    lease: Lease,
}

impl Fixture {
    fn new() -> Result<Self> {
        let root = tempfile::tempdir().unwrap();
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let control = Signer::generate()?;
        let scope = Scope {
            org: OrganizationId::generate(),
            project: ProjectId::generate(),
        };
        let lease = Lease {
            id: Uuid::new_v4(),
            operation: OperationId::generate(),
            sandbox: SandboxId::generate(),
            node: NodeId::generate(),
            generation: Generation::FIRST,
            fence: Fence::FIRST.next()?,
            resources: Resources {
                cpu_millis: 1000,
                memory_mib: 384,
                disk_mib: 5,
                slots: 1,
            },
        };
        let node = Node {
            id: lease.node,
            capacity: lease.resources,
            region: "east".into(),
            failure_domain: "east-a".into(),
            template: "flash.v1".into(),
            template_digest: [3; 32],
            capabilities: orion_runtime_api::flash_registration().capabilities,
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
        };
        let probe = Probe {
            starts: 0,
            renewals: 0,
            status: Status::Stopped,
            disconnected: false,
        };
        let mut agent = Agent::open(
            root.path(),
            node,
            control.public(),
            Signer::generate()?,
            probe,
        )?;
        agent.report(RequestId::generate(), |_| true)?;
        Ok(Self {
            root,
            control,
            agent,
            scope,
            lease,
        })
    }

    fn command(&mut self, action: Action) -> Result<Command> {
        let request = RequestId::generate();
        let bytes = self.agent.offer(self.scope, self.lease, request)?;
        let offer = verify::<Offer>(self.agent.key.public(), &bytes)?;
        assert_eq!(
            (offer.request, offer.scope, offer.lease),
            (request, self.scope, self.lease)
        );
        Ok(Command {
            scope: self.scope,
            lease: self.lease,
            budget_ms: MAX_BUDGET_MS,
            action,
            ticket: RequestId::generate(),
            digest: self.agent.node.template_digest,
            challenge: offer.challenge,
        })
    }

    fn send(&mut self, action: Action) -> Result<Outcome> {
        let cmd = self.command(action)?;
        let bytes = self.agent.apply(&self.control.sign(&cmd)?)?;
        let r = verify::<Receipt>(self.agent.key.public(), &bytes)?;
        assert_eq!(r.command, cmd);
        Ok(r.outcome)
    }

    fn restart(self) -> Result<Self> {
        let Agent {
            node,
            control,
            key,
            runner,
            journal,
            ..
        } = self.agent;
        drop(journal);
        let mut agent = Agent::open(self.root.path(), node, control, key, runner)?;
        agent.report(RequestId::generate(), |_| true)?;
        Ok(Self { agent, ..self })
    }
}

#[test]
fn challenge_is_single_use_and_bound_to_full_assignment() -> Result<()> {
    let mut f = Fixture::new()?;
    let send = |f: &mut Fixture, cmd: Command| f.agent.apply(&f.control.sign(&cmd)?);
    let mut forged = f.command(Action::Start)?;
    forged.lease.resources.disk_mib -= 1;
    assert_eq!(send(&mut f, forged), Err(Code::StaleFence));
    forged = f.command(Action::Start)?;
    forged.scope.project = ProjectId::generate();
    assert_eq!(send(&mut f, forged), Err(Code::StaleFence));
    forged = f.command(Action::Start)?;
    forged.digest[1] ^= 1;
    assert_eq!(send(&mut f, forged), Err(Code::Forbidden));
    let cmd = f.command(Action::Start)?;
    assert_eq!(
        f.agent.apply(&Signer::generate()?.sign(&cmd)?),
        Err(Code::Unauthenticated)
    );
    assert_eq!(f.agent.runner.starts, 0);
    send(&mut f, cmd)?;
    assert_eq!(send(&mut f, cmd), Err(Code::StaleFence));
    assert_eq!(f.send(Action::Start), Err(Code::StaleFence));
    assert_eq!(f.agent.runner.starts, 1);
    Ok(())
}

#[test]
fn reject_wrong_node_bad_slot_and_bad_id() -> Result<()> {
    let mut f = Fixture::new()?;
    let mut invalid = [f.lease; 6];
    invalid[0].id = Uuid::nil();
    invalid[1].node = NodeId::generate();
    invalid[2].resources.cpu_millis -= 1;
    invalid[3].resources.memory_mib -= 1;
    invalid[4].resources.slots = 2;
    invalid[5].resources.disk_mib += 1;
    for lease in invalid {
        assert!(
            f.agent
                .offer(f.scope, lease, RequestId::generate())
                .is_err()
        );
    }
    f.agent.tested_until = Some(Deadline(Deadline::local_millis()));
    assert_eq!(f.send(Action::Start), Err(Code::Unavailable));
    f.agent.report(RequestId::generate(), |_| true)?;
    f.agent.node.draining = true;
    assert_eq!(f.send(Action::Start), Err(Code::Unavailable));
    assert_eq!(f.agent.runner.starts, 0);
    Ok(())
}

#[test]
fn deadlines_include_roundtrip_and_withhold_nearly_expired_ready() -> Result<()> {
    let mut f = Fixture::new()?;
    for ms in [0, 1000, 5000, 15001, u64::MAX] {
        let mut cmd = f.command(Action::Start)?;
        cmd.budget_ms = ms;
        assert_eq!(
            f.agent.apply(&f.control.sign(&cmd)?),
            Err(Code::DeadlineExceeded)
        );
    }
    let cmd = f.command(Action::Start)?;
    f.agent.pending.as_mut().unwrap().sent = Deadline::local_millis().saturating_sub(2001);
    assert_eq!(
        f.agent.apply(&f.control.sign(&cmd)?),
        Err(Code::DeadlineExceeded)
    );
    let sent = Deadline::local_millis().saturating_sub(500);
    assert_eq!(Deadline::issue(sent, 15000)?.as_millis(), sent + 14000);
    assert_eq!(
        Deadline::from_local_millis(u64::MAX),
        Err(Code::DeadlineExceeded)
    );
    assert_eq!(f.agent.runner.starts, 0);
    assert_eq!(f.send(Action::Start)?, Outcome::Ready);
    f.agent.runner.status = Status::Ready(Deadline(Deadline::local_millis() + 3900));
    assert_eq!(f.send(Action::Inspect)?, Outcome::Unknown);
    Ok(())
}

#[test]
fn renewal_cannot_resurrect_an_expired_runner() -> Result<()> {
    let mut f = Fixture::new()?;
    assert_eq!(f.send(Action::Renew), Err(Code::StaleFence));
    assert_eq!(f.send(Action::Start)?, Outcome::Ready);
    assert_eq!(f.send(Action::Renew)?, Outcome::Ready);
    f.agent.runner.status = Status::Ready(Deadline(Deadline::local_millis()));
    assert_eq!(f.send(Action::Renew), Err(Code::DeadlineExceeded));
    assert_eq!(f.agent.runner.renewals, 1);
    f.agent.runner.status = Status::Stopped;
    assert_eq!(f.send(Action::Renew)?, Outcome::Stopped);
    assert_eq!(f.send(Action::Renew), Err(Code::StaleFence));
    Ok(())
}

#[test]
fn stop_intent_survives_restart_and_rejects_reactivation() -> Result<()> {
    for disconnected in [false, true] {
        let mut f = Fixture::new()?;
        assert_eq!(f.send(Action::Stop), Err(Code::StaleFence));
        assert_eq!(f.send(Action::Start)?, Outcome::Ready);
        let renew = f.command(Action::Renew)?;
        f.agent.runner.disconnected = disconnected;
        let expected = if disconnected {
            Outcome::Unknown
        } else {
            Outcome::Stopped
        };
        assert_eq!(f.send(Action::Stop)?, expected);
        assert_eq!(
            f.agent.apply(&f.control.sign(&renew)?),
            Err(Code::StaleFence)
        );
        let mut f = f.restart()?;
        f.agent.runner.disconnected = false;
        assert_eq!(f.send(Action::Inspect)?, expected);
        assert_eq!(f.send(Action::Renew), Err(Code::StaleFence));
        assert_eq!(f.send(Action::Start), Err(Code::StaleFence));
        assert_eq!(f.send(Action::Stop), Err(Code::StaleFence));
        f.agent.runner.status = Status::Stopped;
        assert_eq!(f.send(Action::Inspect)?, Outcome::Stopped);
        assert_eq!(f.agent.runner.renewals, 0);
    }
    Ok(())
}

#[test]
fn restart_before_or_after_start_may_only_inspect() -> Result<()> {
    for activated in [false, true] {
        let mut f = Fixture::new()?;
        let cmd = f.command(Action::Start)?;
        let bytes = f.control.sign(&cmd)?;
        f.agent.journal.intent(&cmd, &bytes)?;
        if activated {
            f.agent
                .runner
                .start(&cmd, Deadline::issue(Deadline::local_millis(), 15000)?)?;
        }
        // Control never saw a receipt. Reopening must recover even this gap.
        let mut f = f.restart()?;
        assert_eq!(f.agent.apply(&bytes), Err(Code::StaleFence));
        assert_eq!(f.send(Action::Start), Err(Code::StaleFence));
        assert_eq!(
            f.send(Action::Inspect)?,
            if activated {
                Outcome::Ready
            } else {
                Outcome::Stopped
            }
        );
        assert_eq!(f.agent.runner.starts, u32::from(activated));
    }
    Ok(())
}

#[test]
fn negative_inspection_retires_unseen_start_through_restart() -> Result<()> {
    let mut f = Fixture::new()?;
    let cmd = f.command(Action::Start)?;
    assert_eq!(f.send(Action::Inspect)?, Outcome::Stopped);
    assert_eq!(f.agent.apply(&f.control.sign(&cmd)?), Err(Code::StaleFence));
    let mut f = f.restart()?;
    assert_eq!(f.send(Action::Start), Err(Code::StaleFence));
    assert_eq!(f.send(Action::Renew), Err(Code::StaleFence));
    assert_eq!(f.agent.runner.starts, 0);
    Ok(())
}

#[test]
fn disputed_slot_and_fence_stay_reserved_through_restart() -> Result<()> {
    let mut f = Fixture::new()?;
    f.agent.runner.disconnected = true;
    assert_eq!(f.send(Action::Start)?, Outcome::Unknown);
    let mut f = f.restart()?;
    let old = f.lease;
    f.lease.sandbox = SandboxId::generate();
    f.lease.id = Uuid::new_v4();
    assert_eq!(f.send(Action::Start), Err(Code::ResourceExhausted));
    f.lease.sandbox = old.sandbox;
    assert_eq!(f.send(Action::Start), Err(Code::StaleFence));
    f.lease.fence = old.fence.next()?;
    assert_eq!(f.send(Action::Start), Err(Code::Conflict));
    f.agent.runner.disconnected = false;
    assert_eq!(f.send(Action::Start), Err(Code::Conflict));
    f.agent.runner.status = Status::Stopped;
    assert_eq!(f.send(Action::Start)?, Outcome::Ready);
    let mut f = f.restart()?;
    f.lease = old;
    assert_eq!(f.send(Action::Inspect), Err(Code::StaleFence));
    assert_eq!(f.send(Action::Renew), Err(Code::StaleFence));
    assert_eq!(f.agent.runner.starts, 2);
    Ok(())
}

#[test]
fn failed_heartbeat_disarms_pending_and_suppresses_readiness_until_retest() -> Result<()> {
    use orion_protocol::activation::Report;
    let mut f = Fixture::new()?;
    let cmd = f.command(Action::Start)?;
    let challenge = RequestId::generate();
    let bytes = f.agent.report(challenge, |_| false)?;
    let report = verify::<Report>(f.agent.key.public(), &bytes)?;
    assert_eq!(report.challenge, challenge);
    assert!(!report.node.healthy);
    assert_eq!(f.agent.apply(&f.control.sign(&cmd)?), Err(Code::StaleFence));
    assert_eq!(f.send(Action::Start), Err(Code::Unavailable));
    f.agent.report(RequestId::generate(), |_| true)?;
    assert_eq!(f.send(Action::Start)?, Outcome::Ready);
    f.agent.report(RequestId::generate(), |_| false)?;
    assert_eq!(f.send(Action::Inspect)?, Outcome::Unknown);
    assert_eq!(f.send(Action::Renew), Err(Code::Unavailable));
    f.agent.report(RequestId::generate(), |_| true)?;
    assert_eq!(f.send(Action::Inspect)?, Outcome::Ready);
    Ok(())
}
