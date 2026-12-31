//! Withdrawal does not transfer authority to another generation of writer.
use super::*;

pub(super) fn version(lab: &Lab) -> Result<ResourceVersion> {
    lab.db.pool(1).transaction(lab.db.scope, |r| {
        Ok(r.get(lab.op.resource_id)?
            .lifecycle
            .metadata
            .resource_version)
    })
}

fn withdraw(lab: &Lab, lease: Lease) -> Result<()> {
    Reconciler {
        scheduler: &lab.db.scheduler(1),
        control: &lab.control,
    }
    .request_stop(lab.db.scope, lease, version(lab)?)
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn stop_invalidates_pending_renewal_and_guards_the_draining_writer() -> Result<()> {
    let lab = Lab::new()?;
    let db = &lab.db;
    let mut node = Local(lab.agent(Slot::default())?);
    let pool = db.scheduler(1);
    let scope = db.scope;
    let api = db.pool(1);
    let sibling = Scope {
        project: ProjectId::generate(),
        ..scope
    };
    db.provision(sibling);
    let lease = lab.reserve()?;
    let stop = |scope, lease, version| pool.transaction(scope, |r| r.request_stop(lease, version));
    assert_eq!(stop(scope, lease, version(&lab)?), Err(Code::Conflict));
    assert_eq!(lab.step(&mut node)?, Outcome::Ready);
    let prior = version(&lab)?;
    let delayed = prepare(&lab, &mut node.0, lease)?;
    assert_eq!(delayed.action, Action::Renew);
    let receipt = node.0.apply(&lab.control.sign(&delayed)?)?;
    assert_eq!(
        api.transaction(scope, |r| r.request_stop(lease, prior)),
        Err(Code::Forbidden)
    );
    assert_eq!(stop(sibling, lease, prior), Err(Code::NotFound));
    assert_eq!(
        stop(scope, lease, prior.next()?),
        Err(Code::PreconditionFailed)
    );
    assert_eq!(
        stop(
            scope,
            Lease {
                fence: lease.fence.next()?,
                ..lease
            },
            prior
        ),
        Err(Code::StaleFence)
    );
    let pending = stop(scope, lease, prior)?;
    let generation = lease.generation.next()?;
    assert_eq!(pending.metadata.generation, generation);
    assert_eq!(pending.desired_state, Desired::Stopped);
    assert_eq!(stop(scope, lease, prior), Err(Code::PreconditionFailed));
    assert_eq!(
        pool.transaction(scope, |r| r.accept_activation(lease, &receipt)),
        Err(Code::StaleFence)
    );
    assert_eq!(
        api.transaction(scope, |r| r.observe(
            lease.sandbox,
            generation,
            lease.fence,
            Phase::Stopped,
            1
        )),
        Err(Code::StaleFence)
    );
    assert_eq!(
        api.transaction(scope, |r| r.request(
            lease.sandbox,
            Kind::Delete,
            pending.metadata.resource_version,
            1
        )),
        Err(Code::Conflict)
    );
    lab.check(Phase::Stopping, State::Succeeded, None, 1)?;
    let cmd = prepare(&lab, &mut node.0, lease)?;
    assert_eq!(cmd.action, Action::Stop);
    let bytes = node.0.apply(&lab.control.sign(&cmd)?)?;
    let key = Signer::from_pkcs8(&lab.key)?;
    let forged = key.sign(&Receipt {
        command: cmd,
        outcome: Outcome::Ready,
    })?;
    let accept = |data| pool.transaction(scope, |r| r.accept_activation(lease, data));
    assert_eq!(accept(&forged), Err(Code::StaleFence));
    assert_eq!(
        pool.transaction(scope, |r| {
            r.accept_activation(lease, &bytes)?;
            Err::<(), _>(Code::Cancelled)
        }),
        Err(Code::Cancelled)
    );
    lab.check(Phase::Stopping, State::Succeeded, None, 1)?;
    assert_eq!(accept(&bytes)?, Outcome::Stopped);
    assert_eq!(accept(&bytes), Err(Code::StaleFence));
    lab.check(Phase::Stopped, State::Succeeded, None, 0)?;
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn lost_stop_inspects_before_retry_without_advertising_ready() -> Result<()> {
    for after_effect in [true, false] {
        let lab = Lab::new()?;
        let scope = lab.db.scope;
        let scan = || {
            lab.db
                .scheduler(1)
                .transaction(scope, |r| r.activations(None, 8))
        };
        let mut node = Local(lab.agent(Slot::default())?);
        assert_eq!(lab.step(&mut node)?, Outcome::Ready);
        let lease = lab.lease()?;
        withdraw(&lab, lease)?;
        assert_eq!(scan()?, [lab.op.id]);
        let mut broken = Partition {
            agent: node.0,
            after_effect,
            delayed: vec![],
        };
        assert_eq!(lab.step(&mut broken), Err(Code::OutcomeUnknown));
        lab.check(Phase::Stopping, State::Succeeded, None, 1)?;
        assert_eq!(scan()?, [lab.op.id]);
        let cmd = prepare(&lab, &mut broken.agent, lease)?;
        assert_eq!(cmd.action, Action::Inspect);
        let bytes = broken.agent.apply(&lab.control.sign(&cmd)?)?;
        let result = lab
            .db
            .scheduler(1)
            .transaction(scope, |r| r.accept_activation(lease, &bytes))?;
        if after_effect {
            assert_eq!(result, Outcome::Stopped);
        } else {
            assert_eq!(result, Outcome::Unknown);
            assert_eq!(broken.agent.apply(&broken.delayed), Err(Code::StaleFence));
            lab.check(Phase::Stopping, State::Succeeded, None, 1)?;
            assert_eq!(scan()?, [lab.op.id]);
            assert_eq!(lab.step(&mut Local(broken.agent))?, Outcome::Stopped);
        }
        assert!(scan()?.is_empty());
        lab.check(Phase::Stopped, State::Succeeded, None, 0)?;
    }
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn expired_withdrawal_fails_without_claiming_a_proven_stop() -> Result<()> {
    let lab = Lab::new()?;
    let db = &lab.db;
    let mut node = Local(lab.agent(Slot::default())?);
    assert_eq!(lab.step(&mut node)?, Outcome::Ready);
    let lease = lab.lease()?;
    withdraw(&lab, lease)?;
    let cmd = prepare(&lab, &mut node.0, lease)?;
    let late = node.0.apply(&lab.control.sign(&cmd)?)?;
    let pool = db.scheduler(1);
    let reap = || pool.transaction(db.scope, |r| r.reap_one());
    // Simulate database time across both expiry boundaries.
    db.owner()
        .batch_execute(
            "UPDATE orion.sandbox_leases SET
        created_at=now()-interval '15 seconds', expires_at=now()-interval '1 second'",
        )
        .unwrap();
    assert_eq!(reap()?, None);
    lab.check(Phase::Stopping, State::Succeeded, None, 1)?;
    db.owner()
        .batch_execute("UPDATE orion.sandbox_leases SET expires_at=now()-interval '6 seconds'")
        .unwrap();
    assert_eq!(reap()?, Some(lab.op.id));
    assert_eq!(
        pool.transaction(db.scope, |r| r.accept_activation(lease, &late)),
        Err(Code::StaleFence)
    );
    lab.check(Phase::Failed, State::Succeeded, None, 0)?;
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn only_ephemeral_stopped_activations_support_metadata_only_delete() -> Result<()> {
    for ephemeral in [false, true] {
        let lab = if ephemeral {
            let mut node = profile::node(SLOT);
            node.capabilities = orion_runtime_api::flash_registration().capabilities;
            Lab::with_profile(
                node,
                SandboxSpec::new(
                    RuntimeProfile::Flash,
                    "flash.v2".into(),
                    Limits::new(1000, 384)?,
                    vec![Capability::Script],
                    Labels::new(),
                )?,
            )?
        } else {
            Lab::new()?
        };
        let mut node = Local(lab.agent(Slot::default())?);
        assert_eq!(lab.step(&mut node)?, Outcome::Ready);
        withdraw(&lab, lab.lease()?)?;
        assert_eq!(lab.step(&mut node)?, Outcome::Stopped);
        let db = &lab.db;
        let scope = db.scope;
        let sibling = Scope {
            org: OrganizationId::generate(),
            project: ProjectId::generate(),
        };
        db.provision(sibling);
        let expected = version(&lab)?;
        let deletion = db.pool(1).transaction(scope, |r| {
            r.request(lab.op.resource_id, Kind::Delete, expected, 10)
        })?;
        let drain = |scope| {
            db.scheduler(1)
                .transaction(scope, |r| r.delete_one_stopped())
        };
        assert_eq!(
            db.pool(1).transaction(scope, |r| r.delete_one_stopped()),
            Err(Code::Forbidden)
        );
        assert_eq!(drain(sibling)?, None);
        assert_eq!(drain(scope)?, ephemeral.then_some(deletion.id));
        assert_eq!(drain(scope)?, None);
        let state = db
            .pool(1)
            .transaction(scope, |r| Ok(r.operation(deletion.id)?.state))?;
        assert_eq!(
            state,
            if ephemeral {
                State::Succeeded
            } else {
                State::Pending
            }
        );
        lab.check(
            if ephemeral {
                Phase::Deleted
            } else {
                Phase::Stopped
            },
            State::Succeeded,
            None,
            0,
        )?;
    }
    Ok(())
}
