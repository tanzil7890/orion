//! Exercise the real signed controller and journal against a controlled slot.
//! Linux qualification separately verifies broker durability and KVM.
use super::*;
use orion_placement::Requirements;
use stop::version;

const DISK: u32 = STORED_DISK_MIB;
const RECEIPT: [u8; 32] = [47; 32];

fn needs() -> Requirements {
    Requirements {
        storage_mib: DISK - 1,
        ..profile::needs()
    }
}

fn stored() -> Result<Lab> {
    Lab::with_profile(
        profile::node(Resources {
            disk_mib: DISK,
            ..SLOT
        }),
        profile::spec(),
    )
}

fn controller<'a>(lab: &'a Lab, pool: &'a Pool) -> Reconciler<'a> {
    Reconciler {
        scheduler: pool,
        control: &lab.control,
    }
}

fn charge(lab: &Lab, slots: i64, disk: u32) {
    let row = lab.db.owner().query_one(
        "SELECT used_cpu,used_memory,used_slots,used_disk FROM orion.placement_nodes WHERE node_key=$1",
        &[&&Signer::from_pkcs8(&lab.key).unwrap().public()[..]],
    ).unwrap();
    let usage: Vec<i64> = (0..4).map(|index| row.get(index)).collect();
    assert_eq!(usage, [1000 * slots, 384 * slots, slots, i64::from(disk)]);
}

#[derive(Default)]
struct StoredSlot(Slot);

impl Runner for StoredSlot {
    fn start(&mut self, command: &Command, deadline: Deadline) -> Result<Status> {
        match command.action {
            Action::StartStored => assert_eq!(command.lease.generation, Generation::FIRST),
            Action::Resume { checkpoint } => assert_eq!(checkpoint, RECEIPT),
            _ => panic!("stored activation attempted an unqualified action"),
        }
        self.0.start(command, deadline)
    }
    fn inspect(&mut self, command: &Command) -> Result<Status> {
        self.0.inspect(command)
    }
    fn renew(&mut self, command: &Command, deadline: Deadline) -> Result<Status> {
        self.0.renew(command, deadline)
    }
    fn hibernate(&mut self, command: &Command) -> Result<Status> {
        assert!(matches!(self.inspect(command)?, Status::Ready(_)));
        self.0.stop(command)?;
        Ok(Status::Hibernated {
            checkpoint: RECEIPT,
        })
    }
    fn stop(&mut self, command: &Command) -> Result<Status> {
        self.0.stop(command)
    }
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn lost_capture_and_resume_receipts_converge_by_inspection() -> Result<()> {
    let lab = stored()?;
    let db = &lab.db;
    let s = db.scope;
    let pool = db.scheduler(1);
    let api = db.pool(1);
    let sibling = Scope {
        project: ProjectId::generate(),
        ..s
    };
    db.provision(sibling);
    let ctl = controller(&lab, &pool);
    let scan = || pool.transaction(s, |r| r.activations(None, 8));
    let mut node = Local(lab.agent(StoredSlot::default())?);
    assert_eq!(ctl.step(s, lab.op.id, &needs(), &mut node)?, Outcome::Ready);
    let lease = lab.lease()?;
    assert_eq!(lease.fence, Fence::FIRST.next()?);
    let route = |target| pool.transaction(s, |r| r.route_window(target));
    let prior_route = route(lease)?;
    charge(&lab, 1, DISK);
    let prior = version(&lab)?;
    assert_eq!(
        api.transaction(s, |r| r.request_hibernate(lease, prior)),
        Err(Code::Forbidden)
    );
    assert_eq!(
        ctl.request_hibernate(sibling, lease, prior),
        Err(Code::NotFound)
    );
    assert_eq!(
        ctl.request_hibernate(s, lease, prior.next()?),
        Err(Code::PreconditionFailed)
    );
    let renewal = prepare(&lab, &mut node.0, lease)?;
    let old = node.0.apply(&lab.control.sign(&renewal)?)?;
    let capture = ctl.request_hibernate(s, lease, prior)?;
    assert_eq!(capture.kind, Kind::Hibernate);
    assert_eq!(route(lease), Err(Code::StaleFence));
    assert_eq!(scan()?, [lab.op.id]);
    assert_eq!(
        pool.transaction(s, |r| r.accept_activation(lease, &old)),
        Err(Code::StaleFence)
    );
    let mut broken = Partition {
        agent: node.0,
        after_effect: true,
        delayed: vec![],
    };
    assert_eq!(
        ctl.step(s, lab.op.id, &needs(), &mut broken),
        Err(Code::OutcomeUnknown)
    );
    lab.check(Phase::Hibernating, State::Succeeded, None, 1)?;
    charge(&lab, 1, DISK);
    assert_eq!(scan()?, [lab.op.id]);
    assert_eq!(
        pool.transaction(s, |r| r.accept_activation(lease, &broken.delayed)),
        Err(Code::StaleFence)
    );
    drop(broken);
    // Neither controller nor agent retains volatile knowledge of the VM.
    let restarted = db.scheduler(1);
    let ctl = controller(&lab, &restarted);
    let mut node = Local(lab.agent(StoredSlot::default())?);
    assert_eq!(
        ctl.step(s, lab.op.id, &needs(), &mut node)?,
        Outcome::Hibernated {
            checkpoint: RECEIPT
        }
    );
    assert!(scan()?.is_empty());
    assert_eq!(lab.lease(), Err(Code::StaleFence));
    charge(&lab, 0, DISK);
    let history = api.transaction(s, |r| r.history(capture.id, 0, 8))?;
    assert_eq!(
        history.iter().map(|entry| entry.reason).collect::<Vec<_>>(),
        [
            Reason::Pending,
            Reason::Dispatch,
            Reason::Uncertain,
            Reason::Success
        ]
    );
    let expected = version(&lab)?;
    let id = lease.sandbox;
    assert_eq!(
        api.transaction(s, |r| r.request_resume(id, expected)),
        Err(Code::Forbidden)
    );
    assert_eq!(
        ctl.request_resume(sibling, id, expected),
        Err(Code::NotFound)
    );
    for kind in [Kind::Delete, Kind::Resume] {
        assert_eq!(
            api.transaction(s, |r| r.request(id, kind, expected, 20)),
            Err(Code::Conflict)
        );
    }
    let resume = ctl.request_resume(s, id, expected)?;
    assert_eq!(scan()?, [resume.id]);
    assert_eq!(
        ctl.request_resume(s, id, expected),
        Err(Code::PreconditionFailed)
    );
    assert_eq!(
        api.transaction(s, |r| r.observe(
            id,
            lease.generation.next()?.next()?,
            lease.fence,
            Phase::Ready,
            20
        )),
        Err(Code::StaleFence)
    );
    let mut broken = Partition {
        agent: node.0,
        after_effect: true,
        delayed: vec![],
    };
    assert_eq!(
        ctl.step(s, resume.id, &needs(), &mut broken),
        Err(Code::OutcomeUnknown)
    );
    let current = pool.transaction(s, |r| r.assignment(resume.id))?;
    assert_eq!(route(current), Err(Code::StaleFence));
    assert_ne!(current.id, lease.id);
    assert_eq!(current.node, lease.node);
    assert_eq!(current.fence, lease.fence.next()?);
    assert_eq!(current.generation, lease.generation.next()?.next()?);
    assert_eq!(current.resources, lease.resources);
    assert_eq!(
        pool.transaction(s, |r| r.accept_activation(current, &broken.delayed)),
        Err(Code::StaleFence)
    );
    let mut node = Local(broken.agent);
    assert_eq!(ctl.step(s, resume.id, &needs(), &mut node)?, Outcome::Ready);
    assert_eq!(route(lease), Err(Code::StaleFence));
    assert!(route(current)?.revision.get() > prior_route.revision.get());
    assert_eq!(
        pool.transaction(s, |r| r.operation(resume.id))?.state,
        State::Succeeded
    );
    assert_eq!(
        ctl.request_stop(s, lease, version(&lab)?),
        Err(Code::StaleFence)
    );
    assert_eq!(ctl.step(s, resume.id, &needs(), &mut node)?, Outcome::Ready);
    ctl.request_stop(s, current, version(&lab)?)?;
    charge(&lab, 1, DISK);
    assert_eq!(
        ctl.step(s, resume.id, &needs(), &mut node)?,
        Outcome::Stopped
    );
    charge(&lab, 0, 0);
    let expected = version(&lab)?;
    let deletion = api.transaction(s, |r| r.request(id, Kind::Delete, expected, 21))?;
    assert_eq!(pool.transaction(sibling, |r| r.delete_one_stopped())?, None);
    assert_eq!(
        pool.transaction(s, |r| r.delete_one_stopped())?,
        Some(deletion.id)
    );
    assert_eq!(pool.transaction(s, |r| r.delete_one_stopped())?, None);
    lab.check(Phase::Deleted, State::Succeeded, None, 0)
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn rollback_and_competing_placements_cannot_steal_sleeping_disk() -> Result<()> {
    let lab = stored()?;
    let db = &lab.db;
    let s = db.scope;
    let pool = db.scheduler(2);
    let ctl = controller(&lab, &pool);
    let mut node = Local(lab.agent(StoredSlot::default())?);
    assert_eq!(
        ctl.step(s, lab.op.id, &profile::needs(), &mut node),
        Err(Code::UnsupportedCapability)
    );
    charge(&lab, 0, 0);
    assert_eq!(ctl.step(s, lab.op.id, &needs(), &mut node)?, Outcome::Ready);
    let lease = lab.lease()?;
    let capture = ctl.request_hibernate(s, lease, version(&lab)?)?;
    assert_eq!(capture.state, State::Pending);
    let request = RequestId::generate();
    let offer = node.0.offer(s, lease, request)?;
    assert_eq!(
        pool.transaction(s, |r| {
            r.prepare_activation(lease, request, &offer)?;
            Err::<(), _>(Code::Cancelled)
        }),
        Err(Code::Cancelled)
    );
    assert_eq!(pool.transaction(s, |r| r.operation(capture.id))?, capture);
    let cmd = prepare(&lab, &mut node.0, lease)?;
    let bytes = node.0.apply(&lab.control.sign(&cmd)?)?;
    let signer = Signer::from_pkcs8(&lab.key)?;
    for outcome in [
        Outcome::Ready,
        Outcome::Hibernated {
            checkpoint: [0; 32],
        },
    ] {
        let wrong = signer.sign(&Receipt {
            command: cmd,
            outcome,
        })?;
        assert_eq!(
            pool.transaction(s, |r| r.accept_activation(lease, &wrong)),
            Err(Code::StaleFence)
        );
    }
    assert_eq!(
        pool.transaction(s, |r| {
            r.accept_activation(lease, &bytes)?;
            Err::<(), _>(Code::Cancelled)
        }),
        Err(Code::Cancelled)
    );
    charge(&lab, 1, DISK);
    assert_eq!(
        pool.transaction(s, |r| r.operation(capture.id))?.state,
        State::Running
    );
    // Simulate process exit after the actual receipt, before DB acceptance.
    db.owner()
        .batch_execute("UPDATE orion.sandbox_leases SET pending_until='epoch'")
        .unwrap();
    assert_eq!(
        pool.transaction(s, |r| r.accept_activation(lease, &bytes)),
        Err(Code::StaleFence)
    );
    assert_eq!(
        pool.transaction(s, |r| r.activations(None, 8))?,
        [lab.op.id]
    );
    assert_eq!(
        ctl.step(s, lab.op.id, &needs(), &mut node)?,
        Outcome::Hibernated {
            checkpoint: RECEIPT
        }
    );
    charge(&lab, 0, DISK);
    let sibling = Scope {
        org: OrganizationId::generate(),
        project: ProjectId::generate(),
    };
    db.provision(sibling);
    let other = pool.transaction(sibling, |r| r.create(&profile::script(), [3; 32], 8))?;
    assert_eq!(
        pool.transaction(sibling, |r| r.reserve_enrolled(other.id, &profile::needs())),
        Err(Code::ResourceExhausted)
    );
    let resume = ctl.request_resume(s, lease.sandbox, version(&lab)?)?;
    let reserve = |requirements: &Requirements| {
        pool.transaction(s, |r| r.reserve_enrolled(resume.id, requirements))
    };
    assert_eq!(
        pool.transaction(s, |r| r.reserve(resume.id, &needs())),
        Err(Code::UnsupportedCapability)
    );
    assert_eq!(
        reserve(&Requirements {
            artifact_mib: 2,
            ..needs()
        }),
        Err(Code::StaleFence)
    );
    assert_eq!(
        reserve(&Requirements {
            snapshot_node: Some(lease.node),
            ..needs()
        }),
        Err(Code::UnsupportedCapability)
    );
    let mut alternative = lab.node.clone();
    alternative.id = NodeId::generate();
    alternative.hints.warm_template = true;
    let alternative_key = Signer::generate()?;
    let owner = &mut db.owner();
    nodes::enroll(owner, &alternative, alternative_key.public())?;
    let challenge = nodes::challenge(owner, alternative.id)?;
    let report = alternative_key.sign(&Report {
        node: alternative,
        challenge,
    })?;
    nodes::heartbeat(owner, alternative_key.public(), &report)?;
    lab.refresh(&mut node.0, false)?;
    assert!(reserve(&needs()).is_err());
    charge(&lab, 0, DISK);
    lab.refresh(&mut node.0, true)?;
    assert_eq!(
        pool.transaction(s, |r| {
            r.reserve_enrolled(resume.id, &needs())?;
            Err::<(), _>(Code::Cancelled)
        }),
        Err(Code::Cancelled)
    );
    charge(&lab, 0, DISK);
    let attempts = std::thread::scope(|threads| {
        let left = threads.spawn(|| reserve(&needs()));
        let right = reserve(&needs());
        [left.join().unwrap(), right]
    });
    assert_eq!(attempts.iter().filter(|attempt| attempt.is_ok()).count(), 1);
    assert!(attempts.contains(&Err(Code::Conflict)));
    let new = pool.transaction(s, |r| r.assignment(resume.id))?;
    assert_eq!(new.node, lease.node);
    assert_eq!(pool.transaction(s, |r| r.release(new)), Err(Code::Conflict));
    charge(&lab, 1, DISK);
    assert_eq!(ctl.step(s, resume.id, &needs(), &mut node)?, Outcome::Ready);
    assert_eq!(
        pool.transaction(s, |r| r.accept_activation(lease, &bytes)),
        Err(Code::StaleFence)
    );
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn expiry_after_withdrawal_never_releases_storage_or_confirms_deletion() -> Result<()> {
    for capturing in [true, false] {
        let lab = stored()?;
        let db = &lab.db;
        let s = db.scope;
        let pool = db.scheduler(1);
        let ctl = controller(&lab, &pool);
        let mut node = Local(lab.agent(StoredSlot::default())?);
        assert_eq!(ctl.step(s, lab.op.id, &needs(), &mut node)?, Outcome::Ready);
        let lease = lab.lease()?;
        let capture = if capturing {
            Some(ctl.request_hibernate(s, lease, version(&lab)?)?)
        } else {
            ctl.request_stop(s, lease, version(&lab)?)?;
            None
        };
        let mut broken = Partition {
            agent: node.0,
            after_effect: false,
            delayed: vec![],
        };
        assert_eq!(
            ctl.step(s, lab.op.id, &needs(), &mut broken),
            Err(Code::OutcomeUnknown)
        );
        let mut node = Local(broken.agent);
        // The missing command never reached the live writer. Inspection
        // cannot make it routable while withdrawal is pending.
        assert_eq!(
            ctl.step(s, lab.op.id, &needs(), &mut node)?,
            Outcome::Unknown
        );
        assert_eq!(node.0.apply(&broken.delayed), Err(Code::StaleFence));
        let cmd = prepare(&lab, &mut node.0, lease)?;
        assert_eq!(
            cmd.action,
            if capturing {
                Action::Hibernate
            } else {
                Action::Stop
            }
        );
        let late = node.0.apply(&lab.control.sign(&cmd)?)?;
        charge(&lab, 1, DISK);
        db.owner()
            .batch_execute(
                "UPDATE orion.sandbox_leases SET created_at=now()-interval '15 seconds',
                     expires_at=now()-interval '6 seconds' WHERE released_at IS NULL",
            )
            .unwrap();
        assert_eq!(pool.transaction(s, |r| r.reap_one())?, Some(lab.op.id));
        assert_eq!(
            pool.transaction(s, |r| r.accept_activation(lease, &late)),
            Err(Code::StaleFence)
        );
        charge(&lab, 0, DISK);
        lab.check(Phase::Failed, State::Succeeded, None, 0)?;
        if let Some(op) = capture {
            assert_eq!(
                pool.transaction(s, |r| r.operation(op.id))?.error,
                Some(Code::OutcomeUnknown)
            );
        }
        let expected = version(&lab)?;
        assert_eq!(
            ctl.request_resume(s, lease.sandbox, expected),
            Err(Code::Conflict)
        );
        assert_eq!(
            pool.transaction(s, |r| r.request(lease.sandbox, Kind::Delete, expected, 10)),
            Err(Code::Conflict)
        );
        assert_eq!(pool.transaction(s, |r| r.delete_one_stopped())?, None);
        charge(&lab, 0, DISK);
    }
    Ok(())
}
