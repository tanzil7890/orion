//! Sharing a project with a runtime must not share dispatch or model quotas.
use super::*;
use orion_application::{Mutation, Principal, QUEUE_LIMIT};
use orion_errors::Result;
use orion_eventing::{Delivery, Outbox, dispatch_once};
use orion_store::model::digest;

fn spec() -> SandboxSpec {
    SandboxSpec::new(
        RuntimeProfile::Auto,
        "dev.v1".into(),
        Limits::new(250, 128).unwrap(),
        vec![Capability::Script],
        Labels::new(),
    )
    .unwrap()
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn model_dispatch_leaves_other_work_untouched_and_rechecks_ownership() -> Result<()> {
    let db = Fixture::new();
    let scope = db.scope;
    let pool = db.pool(1);
    let worker = pool.model_outbox();
    let scheduler = db.scheduler(1);
    let restricted = scheduler.model_outbox();
    assert_eq!(restricted.claim(scope), Err(Code::Forbidden));
    let foreign = pool.transaction(scope, |r| r.create(&spec(), [7; 32], 1))?;
    let ordinary = pool.claim(scope)?.unwrap();
    assert_eq!(ordinary.event.operation, foreign.id);
    assert_eq!(worker.consume(ordinary), Err(Code::NotFound));
    assert_eq!(pool.consume(ordinary)?, Delivery::Applied);
    assert_eq!(worker.acknowledge(ordinary), Err(Code::NotFound));
    pool.acknowledge(ordinary)?;

    let reassigned = pool.transaction(scope, |r| r.create(&spec(), digest(), 2))?;
    let lost = worker.claim(scope)?.unwrap();
    assert_eq!(lost.event.operation, reassigned.id);
    assert_eq!(restricted.consume(lost), Err(Code::Forbidden));
    assert_eq!(restricted.acknowledge(lost), Err(Code::Forbidden));
    let mut owner = db.owner();
    owner
        .execute(
            "UPDATE orion.sandboxes SET assigned_node_id=$1, assignment_generation=generation
         WHERE template_digest=$2",
            &[&Uuid::now_v7(), &&digest()[..]],
        )
        .unwrap();
    assert_eq!(worker.consume(lost), Err(Code::NotFound));
    assert_eq!(worker.acknowledge(lost), Err(Code::NotFound));
    assert_eq!(worker.claim(scope)?, None);

    let next = pool.transaction(scope, |r| r.create(&spec(), digest(), 3))?;
    for _ in 0..2 {
        assert_eq!(dispatch_once(&worker, scope)?, Some(Delivery::Applied));
    }
    assert_eq!(dispatch_once(&worker, scope)?, None);
    let pending = owner.query(
        "SELECT operation_id FROM orion.outbox WHERE delivered_at IS NULL ORDER BY operation_id",
        &[]
    ).unwrap();
    assert_eq!(pending.len(), 3);
    assert!(pending.iter().all(|row| {
        let id = format!("op_{}", row.get::<_, Uuid>(0));
        id == foreign.id.to_string() || id == reassigned.id.to_string()
    }));
    assert_eq!(
        pool.transaction(scope, |r| r.model_operation(next.id))?,
        next
    );
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn queue_limit_is_model_only_atomic_and_replay_safe() -> Result<()> {
    let db = Fixture::new();
    let scope = db.scope;
    let pool = db.pool(2);
    let p = Principal { scope, identity: 1 };
    pool.transaction(scope, |r| {
        for _ in 0..QUEUE_LIMIT {
            r.create(&spec(), [7; 32], 1)?;
        }
        for _ in 0..QUEUE_LIMIT - 1 {
            r.create(&spec(), digest(), 2)?;
        }
        Ok(())
    })?;
    let submit = |key: &str| {
        pool.transaction(scope, |r| {
            r.submit_model(p, key, &Mutation::Create(spec()), 3)
        })
    };
    let a = "model-admission-key-a";
    let b = "model-admission-key-b";
    let (left, right) = std::thread::scope(|threads| {
        let peer = threads.spawn(|| submit(a));
        let here = submit(b);
        (peer.join().unwrap(), here)
    });
    let (winner, loser, operation) = match (left, right) {
        (Ok(op), Err(Code::ResourceExhausted)) => (a, b, op),
        (Err(Code::ResourceExhausted), Ok(op)) => (b, a, op),
        results => panic!("expected one winner, got {results:?}"),
    };
    assert_eq!(submit(winner)?, operation);
    assert_eq!(submit(loser), Err(Code::ResourceExhausted));
    for now in 4..=6 {
        assert!(pool.transaction(scope, |r| r.model_step(now))?);
    }
    // A rejected transaction left neither an idempotency record nor an intent.
    assert_ne!(submit(loser)?.id, operation.id);
    Ok(())
}
