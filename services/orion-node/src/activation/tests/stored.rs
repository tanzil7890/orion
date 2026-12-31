use super::*;

pub(super) const DIGEST: [u8; 32] = [0xab; 32];
const RESUME: Action = Action::Resume { checkpoint: DIGEST };
const SLEEPING: Outcome = Outcome::Hibernated { checkpoint: DIGEST };

fn fixture() -> Result<Fixture> {
    let mut f = Fixture::new()?;
    f.lease.resources.disk_mib = STORED_DISK_MIB;
    f.agent.node.capacity = f.lease.resources;
    f.agent.node.template = "flash.v2".into();
    f.agent
        .node
        .capabilities
        .insert(Capability::DurableCheckpoint);
    f.restart()
}

fn successor(old: Lease) -> Result<Lease> {
    Ok(Lease {
        id: Uuid::new_v4(),
        operation: OperationId::generate(),
        generation: old.generation.next()?.next()?,
        fence: old.fence.next()?,
        ..old
    })
}

#[test]
fn stored_activation_requires_explicit_profile_and_verified_origin() -> Result<()> {
    let mut f = Fixture::new()?;
    assert_eq!(
        f.send(Action::StartStored),
        Err(Code::UnsupportedCapability)
    );
    let mut f = fixture()?;
    f.agent.node.capabilities.insert(Capability::Filesystem);
    assert_eq!(
        f.send(Action::StartStored),
        Err(Code::UnsupportedCapability)
    );
    f.agent.node.capabilities.remove(&Capability::Filesystem);
    f.agent.node.network_class = "proxy".into();
    assert_eq!(
        f.send(Action::StartStored),
        Err(Code::UnsupportedCapability)
    );
    f.agent.node.network_class = "none".into();
    f.lease.resources.disk_mib -= 1;
    assert_eq!(
        f.send(Action::StartStored),
        Err(Code::UnsupportedCapability)
    );
    f.lease.resources.disk_mib += 1;
    f.lease.fence = Fence::FIRST;
    assert_eq!(f.send(Action::StartStored), Err(Code::StaleFence));
    f.lease.fence = Fence::FIRST.next()?;
    assert_eq!(f.send(RESUME), Err(Code::StaleFence));
    assert_eq!(f.send(Action::Start)?, Outcome::Ready);
    assert_eq!(f.send(Action::Hibernate), Err(Code::StaleFence));
    assert_eq!(f.agent.runner.starts, 1);
    Ok(())
}

#[test]
fn lost_hibernate_receipt_survives_restart_and_is_consumed_exactly_once() -> Result<()> {
    let mut f = fixture()?;
    assert_eq!(f.send(Action::StartStored)?, Outcome::Ready);
    assert_eq!(f.send(Action::Renew)?, Outcome::Ready);
    let mut f = f.restart()?;
    let cmd = f.command(Action::Hibernate)?;
    // Lose the reply after the signed receipt was synced. The runner is
    // unavailable to the new node process. Inspect must use the journal.
    f.agent.apply(&f.control.sign(&cmd)?)?;
    f.agent.runner.disconnected = true;
    let mut f = f.restart()?;
    assert_eq!(f.send(Action::Inspect)?, SLEEPING);
    let mut f = f.restart()?;
    assert_eq!(f.send(Action::Inspect)?, SLEEPING);
    for action in [
        Action::Renew,
        Action::Hibernate,
        Action::Stop,
        Action::StartStored,
        RESUME,
    ] {
        assert_eq!(f.send(action), Err(Code::StaleFence));
    }
    let old = f.lease;
    let new = successor(old)?;
    for stale in [
        Lease { id: old.id, ..new },
        Lease {
            operation: old.operation,
            ..new
        },
        Lease {
            generation: old.generation.next()?,
            ..new
        },
        Lease {
            generation: new.generation.next()?,
            ..new
        },
        Lease {
            fence: new.fence.next()?,
            ..new
        },
        Lease {
            sandbox: SandboxId::generate(),
            ..new
        },
    ] {
        f.lease = stale;
        assert_eq!(f.send(RESUME), Err(Code::StaleFence));
    }
    f.lease = new;
    let scope = f.scope;
    f.scope.project = ProjectId::generate();
    assert_eq!(f.send(RESUME), Err(Code::StaleFence));
    f.scope = scope;
    for action in [
        Action::Start,
        Action::Inspect,
        Action::Resume {
            checkpoint: [1; 32],
        },
    ] {
        assert_eq!(f.send(action), Err(Code::StaleFence));
    }
    // While asleep only disk stays reserved. A different sandbox cannot
    // claim the same disk, but resuming this one does not double-count it.
    f.lease = Lease {
        sandbox: SandboxId::generate(),
        ..old
    };
    assert_eq!(f.send(Action::Start), Err(Code::ResourceExhausted));
    assert_eq!(f.agent.runner.starts, 1);
    f.agent.runner.disconnected = false;
    f.lease = new;
    assert_eq!(f.send(RESUME)?, Outcome::Ready);
    let mut f = f.restart()?;
    assert_eq!(f.send(RESUME), Err(Code::StaleFence));
    f.lease = old;
    assert_eq!(f.send(Action::Inspect), Err(Code::StaleFence));
    f.lease = new;
    assert_eq!(f.send(Action::Stop)?, Outcome::Stopped);
    let mut f = f.restart()?;
    assert_eq!(f.send(Action::Inspect)?, Outcome::Stopped);
    assert_eq!(f.agent.runner.starts, 2);
    Ok(())
}

#[test]
fn ambiguous_hibernation_has_no_replacement_or_renewal_authority() -> Result<()> {
    let mut f = fixture()?;
    assert_eq!(f.send(Action::StartStored)?, Outcome::Ready);
    f.agent.runner.disconnected = true;
    assert_eq!(f.send(Action::Hibernate)?, Outcome::Unknown);
    let mut f = f.restart()?;
    f.agent.runner.disconnected = false;
    // Neither an old live observation nor death alone proves publication.
    assert_eq!(f.send(Action::Inspect)?, Outcome::Unknown);
    f.agent.runner.status = Status::Stopped;
    assert_eq!(f.send(Action::Inspect)?, Outcome::Unknown);
    f.agent.runner.status = Status::Hibernated {
        checkpoint: [0; 32],
    };
    assert_eq!(f.send(Action::Inspect)?, Outcome::Unknown);
    assert_eq!(f.send(Action::Renew), Err(Code::StaleFence));
    assert_eq!(f.send(Action::Stop), Err(Code::StaleFence));
    let old = f.lease;
    f.lease = successor(old)?;
    assert_eq!(f.send(RESUME), Err(Code::StaleFence));
    f.lease = old;
    f.agent.runner.status = Status::Hibernated { checkpoint: DIGEST };
    assert_eq!(f.send(Action::Inspect)?, SLEEPING);
    assert_eq!(f.restart()?.send(Action::Inspect)?, SLEEPING);
    Ok(())
}

#[test]
fn stored_inspection_cannot_release_disk_without_cleanup() -> Result<()> {
    let mut f = fixture()?;
    assert_eq!(f.send(Action::StartStored)?, Outcome::Ready);
    f.agent.runner.status = Status::Stopped;
    assert_eq!(f.send(Action::Renew)?, Outcome::Unknown);
    let mut f = f.restart()?;
    assert_eq!(f.send(Action::Inspect)?, Outcome::Unknown);
    f.lease.sandbox = SandboxId::generate();
    assert_eq!(f.send(Action::Start), Err(Code::ResourceExhausted));
    Ok(())
}

#[test]
fn damaged_origin_blocks_storage_recovery() -> Result<()> {
    let mut f = fixture()?;
    f.send(Action::StartStored)?;
    f.send(Action::Renew)?;
    f.send(Action::Hibernate)?;
    let path = fs::read_dir(f.root.path())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    record["origin"] = serde_json::Value::Null;
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    assert_eq!(f.restart().err(), Some(Code::Forbidden));
    Ok(())
}
