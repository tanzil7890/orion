use super::*;
use orion_placement::{Node, Requirements, Resources};

pub(super) fn spec() -> SandboxSpec {
    SandboxSpec::new(
        RuntimeProfile::Flash,
        "flash.v2".into(),
        Limits::new(1000, 384).unwrap(),
        vec![Capability::Script, Capability::DurableCheckpoint],
        Labels::new(),
    )
    .unwrap()
}

pub(super) fn node(capacity: Resources) -> Node {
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

pub(super) fn needs() -> Requirements {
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

use super::reservation::{ONE, accounting};
use orion_errors::Result;
use orion_state_machine::Event;
use orion_store::{Reservation, register_node};

fn start(db: &Fixture) -> Result<(Pool, Reservation)> {
    let pool = db.scheduler(1);
    register_node(&mut db.owner(), &node(ONE))?;
    let op = pool.transaction(db.scope, |r| r.create(&spec(), [3; 32], 10))?;
    let reservation = pool.transaction(db.scope, |r| r.reserve(op.id, &needs()))?;
    Ok((pool, reservation))
}

// Only the owner of the disposable fixture can move database deadlines.
fn expire(db: &Fixture, seconds: i32) {
    let changed = db
        .owner()
        .execute(
            "UPDATE orion.sandbox_leases
        SET created_at=clock_timestamp()-interval '1 minute',
            expires_at=clock_timestamp()-$1::integer*interval '1 second'
        WHERE released_at IS NULL",
            &[&seconds],
        )
        .unwrap();
    assert_eq!(changed, 1);
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn best_eligible_node_then_stable_tie_break_and_fallback() -> Result<()> {
    let db = Fixture::new();
    let pool = db.scheduler(1);
    let mut owner = db.owner();
    let cold = node(ONE);
    let mut a = node(ONE);
    let mut b = node(ONE);
    a.hints.warm_template = true;
    b.hints.warm_template = true;
    let mut drained = node(ONE);
    drained.hints.warm_template = true;
    drained.hints.idle_runner = true;
    drained.draining = true;
    for entry in [&b, &a, &cold, &drained] {
        register_node(&mut owner, entry)?;
    }
    let new = || {
        pool.transaction(db.scope, |r| {
            let op = r.create(&spec(), [3; 32], 10)?;
            r.reserve(op.id, &needs())
        })
    };
    let first = new()?;
    assert_eq!(first.lease.node, a.id.min(b.id));
    assert_eq!(first.decision.factors.locality, 100);
    assert_eq!(new()?.lease.node, a.id.max(b.id));
    assert_eq!(new()?.lease.node, cold.id);
    assert_eq!(new(), Err(Code::ResourceExhausted));
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn freshness_profile_digest_and_capacity_are_enforced_in_the_store() -> Result<()> {
    let db = Fixture::new();
    let pool = db.scheduler(1);
    let mut owner = db.owner();
    let entry = node(ONE);
    let create = |digest| pool.transaction(db.scope, |r| r.create(&spec(), digest, 10));
    let op = create([3; 32])?;
    let reserve = |id| pool.transaction(db.scope, |r| r.reserve(id, &needs()));
    assert_eq!(reserve(op.id), Err(Code::Unavailable));
    register_node(&mut owner, &entry)?;
    let wrong = create([4; 32])?;
    assert_eq!(reserve(wrong.id), Err(Code::IncompatibleTemplate));
    owner
        .batch_execute("UPDATE orion.placement_nodes SET valid_until='epoch'")
        .unwrap();
    assert_eq!(reserve(op.id), Err(Code::Unavailable));
    register_node(&mut owner, &entry)?;
    let lease = reserve(op.id)?.lease;
    let mut changed = entry.clone();
    changed.capacity.memory_mib -= 1;
    assert_eq!(register_node(&mut owner, &changed), Err(Code::Conflict));
    register_node(&mut owner, &entry)?;
    accounting(&db, 1);
    owner
        .batch_execute("UPDATE orion.placement_nodes SET valid_until='epoch'")
        .unwrap();
    assert_eq!(
        pool.transaction(db.scope, |r| r.renew(lease)),
        Err(Code::StaleFence)
    );
    accounting(&db, 1);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn renewal_and_reopen_preserve_authority_but_forged_grants_fail() -> Result<()> {
    let db = Fixture::new();
    let (pool, grant) = start(&db)?;
    let l = grant.lease;
    let s = db.scope;
    let before = pool.transaction(s, |r| r.get(l.sandbox))?;
    assert_eq!(before.assigned_node, Some(l.node));
    assert_eq!(
        before.lifecycle.metadata.resource_version,
        ResourceVersion::new(2)?
    );
    let renewed = pool.transaction(s, |r| r.renew(l))?;
    assert!(renewed >= grant.expires_ms);
    assert_eq!(
        db.scheduler(1)
            .transaction(s, |r| r.assignment(l.operation))?,
        l
    );
    let mut invalid = [l; 7];
    invalid[0].node = NodeId::generate();
    invalid[1].sandbox = SandboxId::generate();
    invalid[2].fence = l.fence.next()?;
    invalid[3].generation = l.generation.next()?;
    invalid[4].resources.memory_mib -= 1;
    invalid[5].resources.slots += 1;
    invalid[6].id = Uuid::new_v4();
    for bad in invalid {
        assert_eq!(pool.transaction(s, |r| r.renew(bad)), Err(Code::StaleFence));
        assert_eq!(
            pool.transaction(s, |r| r.release(bad)),
            Err(Code::StaleFence)
        );
        assert_eq!(
            pool.transaction(s, |r| r.advance_leased(bad, Event::Dispatch, 11)),
            Err(Code::StaleFence)
        );
    }
    assert_eq!(pool.transaction(s, |r| r.get(l.sandbox))?, before);
    assert_eq!(
        pool.transaction(s, |r| r.request(
            l.sandbox,
            Kind::Delete,
            before.lifecycle.metadata.resource_version,
            12
        )),
        Err(Code::Conflict)
    );
    accounting(&db, 1);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn only_the_current_grant_can_report_readiness() -> Result<()> {
    let db = Fixture::new();
    let (pool, grant) = start(&db)?;
    let prior = grant.lease;
    let s = db.scope;
    pool.transaction(s, |r| r.release(prior))?;
    let app = db.pool(1);
    let unleased = || app.transaction(s, |r| r.advance(prior.operation, Event::Dispatch, 11));
    assert_eq!(unleased(), Err(Code::StaleFence));
    assert_eq!(
        app.transaction(s, |r| r.observe(
            prior.sandbox,
            prior.generation,
            prior.fence,
            Phase::Placing,
            11
        )),
        Err(Code::StaleFence)
    );
    let l = pool
        .transaction(s, |r| r.reserve(prior.operation, &needs()))?
        .lease;
    assert_eq!(l.fence, prior.fence.next()?);
    assert_eq!(l.generation, prior.generation);
    assert_ne!(l.id, prior.id);
    assert_eq!(unleased(), Err(Code::StaleFence));
    assert_eq!(
        pool.transaction(s, |r| r.renew(prior)),
        Err(Code::StaleFence)
    );
    assert_eq!(
        pool.transaction(s, |r| r.release(prior)),
        Err(Code::StaleFence)
    );
    assert_eq!(
        pool.transaction(s, |r| r.observe_leased(l, Phase::Placing, 11)),
        Err(Code::Conflict)
    );
    pool.transaction(s, |r| r.advance_leased(l, Event::Dispatch, 11))?;
    assert_eq!(pool.transaction(s, |r| r.release(l)), Err(Code::Conflict));
    for phase in [Phase::Placing, Phase::Starting] {
        pool.transaction(s, |r| r.observe_leased(l, phase, 12))?;
    }
    assert_eq!(
        pool.transaction(s, |r| r.observe_leased(prior, Phase::Ready, 12)),
        Err(Code::StaleFence)
    );
    assert_eq!(
        app.transaction(s, |r| r.observe(
            l.sandbox,
            l.generation,
            l.fence,
            Phase::Ready,
            12
        )),
        Err(Code::StaleFence)
    );
    assert_eq!(
        pool.transaction(s, |r| r.advance_leased(l, Event::Success, 13)),
        Err(Code::Conflict)
    );
    pool.transaction(s, |r| r.observe_leased(l, Phase::Ready, 14))?;
    let complete = pool.transaction(s, |r| r.advance_leased(l, Event::Success, 15))?;
    assert_eq!(complete.state, State::Succeeded);
    accounting(&db, 1);
    expire(&db, 6);
    pool.transaction(s, |r| r.reap(l.operation))?;
    accounting(&db, 0);
    assert_eq!(
        app.transaction(s, |r| r.get(l.sandbox))?
            .lifecycle
            .status
            .phase,
        Phase::Failed
    );
    assert_eq!(app.transaction(s, |r| r.operation(l.operation))?, complete);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn expired_authority_cannot_renew_release_or_bypass_the_safety_margin() -> Result<()> {
    let db = Fixture::new();
    let (pool, grant) = start(&db)?;
    let s = db.scope;
    let l = grant.lease;
    expire(&db, 0);
    assert_eq!(
        pool.transaction(s, |r| r.reap(l.operation)),
        Err(Code::StaleFence)
    );
    assert_eq!(
        pool.transaction(s, |r| r.assignment(l.operation)),
        Err(Code::StaleFence)
    );
    assert_eq!(pool.transaction(s, |r| r.renew(l)), Err(Code::StaleFence));
    assert_eq!(pool.transaction(s, |r| r.release(l)), Err(Code::StaleFence));
    assert_eq!(
        pool.transaction(s, |r| r.advance_leased(l, Event::Dispatch, 12)),
        Err(Code::StaleFence)
    );
    assert_eq!(
        pool.transaction(s, |r| r.reserve(l.operation, &needs())),
        Err(Code::Conflict)
    );
    accounting(&db, 1);
    expire(&db, 6);
    pool.transaction(s, |r| r.reap(l.operation))?;
    accounting(&db, 0);
    let next = pool
        .transaction(s, |r| r.reserve(l.operation, &needs()))?
        .lease;
    assert_eq!(next.fence, l.fence.next()?);
    assert_eq!(
        pool.transaction(s, |r| r.reap(l.operation)),
        Err(Code::StaleFence)
    );
    assert_eq!(pool.transaction(s, |r| r.release(l)), Err(Code::StaleFence));
    accounting(&db, 1);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn disposition_distinguishes_failed_activation_and_unresolved_execution() -> Result<()> {
    let db = Fixture::new();
    let (pool, grant) = start(&db)?;
    let s = db.scope;
    let l = grant.lease;
    pool.transaction(s, |r| r.advance_leased(l, Event::Dispatch, 11))?;
    let failed = pool.transaction(s, |r| {
        r.advance_leased(l, Event::Failure(Code::Unavailable), 12)
    })?;
    assert_eq!(failed.state, State::Failed);
    accounting(&db, 0);
    let op = pool.transaction(s, |r| r.create(&spec(), [3; 32], 13))?;
    let next = pool.transaction(s, |r| r.reserve(op.id, &needs()))?.lease;
    pool.transaction(s, |r| r.advance_leased(next, Event::Dispatch, 14))?;
    expire(&db, 6);
    assert_eq!(
        pool.transaction(s, |r| r.observe_leased(next, Phase::Placing, 15)),
        Err(Code::StaleFence)
    );
    pool.transaction(s, |r| r.reap(op.id))?;
    accounting(&db, 0);
    let unknown = pool.transaction(s, |r| r.operation(op.id))?;
    assert_eq!(unknown.state, State::Running);
    assert_eq!(unknown.error, Some(Code::OutcomeUnknown));
    assert_eq!(
        pool.transaction(s, |r| r.reserve(op.id, &needs())),
        Err(Code::Conflict)
    );
    assert_eq!(
        pool.transaction(s, |r| r.advance_leased(next, Event::Success, 15)),
        Err(Code::StaleFence)
    );
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn lease_expiry_between_write_and_commit_rolls_back_the_transition() -> Result<()> {
    let db = Fixture::new();
    let (pool, grant) = start(&db)?;
    let s = db.scope;
    let l = grant.lease;
    let mut owner = db.owner();
    owner
        .batch_execute(
            "UPDATE orion.sandbox_leases SET expires_at=clock_timestamp()+interval '1 second'",
        )
        .unwrap();
    let mut staged = false;
    let result=pool.transaction(s,|r| {
        r.advance_leased(l,Event::Dispatch,11)?;
        staged=true;
        owner.query_one("SELECT pg_sleep(greatest(0,extract(epoch FROM expires_at-clock_timestamp()))::double precision)
            FROM orion.sandbox_leases",&[]).unwrap();
        Ok(())
    });
    assert!(staged);
    assert_eq!(result, Err(Code::StaleFence));
    assert_eq!(
        pool.transaction(s, |r| r.operation(l.operation))?.state,
        State::Pending
    );
    assert_eq!(
        pool.transaction(s, |r| r.history(l.operation, 0, 10))?
            .len(),
        1
    );
    accounting(&db, 1);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn a_renewal_cannot_commit_after_the_original_deadline() -> Result<()> {
    let db = Fixture::new();
    let (pool, grant) = start(&db)?;
    let mut owner = db.owner();
    owner
        .batch_execute(
            "UPDATE orion.sandbox_leases SET expires_at=clock_timestamp()+interval '1 second'",
        )
        .unwrap();
    let mut renewed = false;
    let result=pool.transaction(db.scope,|r| {
        r.renew(grant.lease)?;
        renewed=true;
        // This independent snapshot still sees the old committed deadline.
        owner.query_one("SELECT pg_sleep(greatest(0,extract(epoch FROM expires_at-clock_timestamp()))::double precision)
            FROM orion.sandbox_leases",&[]).unwrap();
        Ok(())
    });
    assert!(renewed);
    assert_eq!(result, Err(Code::StaleFence));
    assert_eq!(
        pool.transaction(db.scope, |r| r.renew(grant.lease)),
        Err(Code::StaleFence)
    );
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn a_phase_report_alone_cannot_reactivate_failed_work() -> Result<()> {
    let db = Fixture::new();
    let (pool, grant) = start(&db)?;
    let l = grant.lease;
    pool.transaction(db.scope, |r| r.advance_leased(l, Event::Dispatch, 11))?;
    assert_eq!(
        pool.transaction(db.scope, |r| r.observe_leased(l, Phase::Failed, 12)),
        Err(Code::Conflict)
    );
    pool.transaction(db.scope, |r| {
        r.advance_leased(l, Event::Failure(Code::Unavailable), 13)
    })?;
    assert_eq!(
        pool.transaction(db.scope, |r| r.observe_leased(l, Phase::Starting, 14)),
        Err(Code::StaleFence)
    );
    accounting(&db, 0);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn a_drain_after_reservation_stops_new_activation_without_forgiving_usage() -> Result<()> {
    let db = Fixture::new();
    let s = db.scope;
    let pool = db.scheduler(1);
    let mut node = node(ONE);
    register_node(&mut db.owner(), &node)?;
    let op = pool.transaction(s, |r| r.create(&spec(), [3; 32], 10))?;
    let lease = pool.transaction(s, |r| r.reserve(op.id, &needs()))?.lease;
    node.draining = true;
    register_node(&mut db.owner(), &node)?;
    assert_eq!(
        pool.transaction(s, |r| r.advance_leased(lease, Event::Dispatch, 11)),
        Err(Code::Unavailable)
    );
    assert_eq!(
        pool.transaction(s, |r| r.renew(lease)),
        Err(Code::StaleFence)
    );
    accounting(&db, 1);
    pool.transaction(s, |r| r.release(lease))?;
    assert_eq!(
        pool.transaction(s, |r| r.reserve(op.id, &needs())),
        Err(Code::Unavailable)
    );
    node.draining = false;
    node.healthy = false;
    register_node(&mut db.owner(), &node)?;
    assert_eq!(
        pool.transaction(s, |r| r.reserve(op.id, &needs())),
        Err(Code::Unavailable)
    );
    accounting(&db, 0);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn restart_reaps_only_expired_work_in_the_authorized_project() -> Result<()> {
    let db = Fixture::new();
    let (pool, grant) = start(&db)?;
    let sibling = Scope {
        project: ProjectId::generate(),
        ..db.scope
    };
    db.provision(sibling);
    drop(pool);
    let pool = db.scheduler(1);
    assert_eq!(pool.transaction(db.scope, |r| r.reap_one())?, None);
    expire(&db, 6);
    assert_eq!(pool.transaction(sibling, |r| r.reap_one())?, None);
    accounting(&db, 1);
    assert_eq!(
        pool.transaction(db.scope, |r| r.reap_one())?,
        Some(grant.lease.operation)
    );
    assert_eq!(pool.transaction(db.scope, |r| r.reap_one())?, None);
    accounting(&db, 0);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn project_spread_breaks_an_otherwise_equal_score_across_failure_domains() -> Result<()> {
    let db = Fixture::new();
    let pool = db.scheduler(1);
    let reserve = || {
        pool.transaction(db.scope, |r| {
            let op = r.create(&spec(), [3; 32], 10)?;
            r.reserve(op.id, &needs())
        })
    };
    register_node(&mut db.owner(), &node(ONE))?;
    let initial = reserve()?;
    let mut nodes = [node(ONE), node(ONE)];
    nodes.sort_by_key(|n| n.id);
    // Give the higher ID a different failure domain. Without the spread
    // preference the stable ID tie-break would pick the lower ID.
    nodes[1].failure_domain = "us-east-b".into();
    for n in &nodes {
        register_node(&mut db.owner(), n)?;
    }
    let spread = reserve()?;
    let fallback = reserve()?;
    assert_eq!(spread.lease.node, nodes[1].id);
    assert_eq!(fallback.lease.node, nodes[0].id);
    assert_eq!(
        spread.decision.factors.spread,
        initial.decision.factors.spread
    );
    assert!(spread.decision.factors.spread > fallback.decision.factors.spread);
    Ok(())
}
