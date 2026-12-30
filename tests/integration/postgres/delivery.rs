use super::*;
use orion_application::{Mutation, Principal};
use orion_errors::Result;
use orion_eventing::{Delivery, Outbox, Topic, dispatch_once};
use orion_state_machine::Event;
use orion_store::Reason;
use postgres::error::SqlState;

fn submit(pool: &Pool, scope: Scope) -> Result<Operation> {
    pool.transaction(scope, |r| {
        r.submit(
            Principal { scope, identity: 9 },
            "delivery-test-key",
            &Mutation::Create(lifecycle::spec()),
            Some([4; 32]),
            10,
        )
    })
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn workers_skip_locked_rows_and_concurrent_consumers_commit_one_effect() -> Result<()> {
    let db = Fixture::new();
    let pool = db.pool(2);
    let op = submit(&pool, db.scope)?;
    let mut owner = db.owner();
    let mut lock = owner.transaction().unwrap();
    let held: Uuid = lock
        .query_one(
            "SELECT id FROM orion.outbox ORDER BY queued_at,id LIMIT 1 FOR UPDATE",
            &[],
        )
        .unwrap()
        .get(0);
    let first = pool.claim(db.scope)?.unwrap();
    assert_ne!(first.event.id, held);
    assert_eq!(first.event.operation, op.id);
    assert_eq!(pool.claim(db.scope)?, None);
    lock.rollback().unwrap();
    let other = pool.claim(db.scope)?.unwrap();
    assert_eq!(other.event.id, held);
    assert_ne!(other.event.topic, first.event.topic);
    assert_eq!(pool.claim(db.scope)?, None);
    let (a, b) = std::thread::scope(|threads| {
        let worker = threads.spawn(|| pool.consume(first));
        let b = pool.consume(first);
        (worker.join().unwrap(), b)
    });
    use Delivery::{Applied, Duplicate};
    assert!(matches!(
        (a?, b?),
        (Applied, Duplicate) | (Duplicate, Applied)
    ));
    assert_eq!(pool.acknowledge(other), Err(Code::PreconditionFailed));
    pool.acknowledge(first)?;
    assert_eq!(pool.consume(other)?, Applied);
    pool.acknowledge(other)?;
    assert_eq!(dispatch_once(&pool, db.scope)?, None);
    assert_eq!(
        owner.query("SELECT * FROM orion.inbox", &[]).unwrap().len(),
        2
    );
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn abandoned_claim_cannot_consume_or_acknowledge_a_replacement() -> Result<()> {
    let db = Fixture::new();
    let pool = db.pool(1);
    submit(&pool, db.scope)?;
    let stale = pool.claim(db.scope)?.unwrap();
    db.owner()
        .execute(
            "UPDATE orion.outbox SET lease_until='epoch' WHERE id=$1",
            &[&stale.event.id],
        )
        .unwrap();
    assert_eq!(pool.consume(stale), Err(Code::StaleFence));
    let live = pool.claim(db.scope)?.unwrap();
    assert_eq!(live.event, stale.event);
    assert_ne!(live.token, stale.token);
    let mut invalid = [live; 6];
    invalid[0].event.scope.project = ProjectId::generate();
    invalid[1].event.scope.org = OrganizationId::generate();
    invalid[2].event.version += 1;
    invalid[3].event.operation = OperationId::generate();
    invalid[4].event.topic = match live.event.topic {
        Topic::Audit => Topic::Reconcile,
        Topic::Reconcile => Topic::Audit,
    };
    invalid[5].event.id = Uuid::now_v7();
    for claim in invalid {
        assert_eq!(pool.consume(claim), Err(Code::StaleFence));
    }
    assert_eq!(pool.consume(live)?, Delivery::Applied);
    for claim in invalid.into_iter().chain([stale]) {
        assert_eq!(pool.acknowledge(claim), Err(Code::StaleFence));
    }
    pool.acknowledge(live)?;
    assert_eq!(pool.acknowledge(live), Err(Code::StaleFence));
    assert_eq!(pool.consume(live), Err(Code::StaleFence));
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn a_failed_consumer_never_completes_or_acknowledges_delivery() -> Result<()> {
    let db = Fixture::new();
    let pool = db.pool(1);
    submit(&pool, db.scope)?;
    let claim = pool.claim(db.scope)?.unwrap();
    let mut owner = db.owner();
    owner
        .batch_execute("ALTER TABLE orion.inbox ADD CONSTRAINT unavailable CHECK(false)")
        .unwrap();
    assert_eq!(pool.consume(claim), Err(Code::InvalidArgument));
    assert_eq!(pool.acknowledge(claim), Err(Code::PreconditionFailed));
    owner
        .batch_execute("ALTER TABLE orion.inbox DROP CONSTRAINT unavailable")
        .unwrap();
    assert_eq!(pool.consume(claim)?, Delivery::Applied);
    pool.acknowledge(claim)?;
    // A changed event ID cannot deliver the same logical version twice.
    let err = owner
        .execute(
            "INSERT INTO orion.outbox
        (tenant_id,project_id,id,operation_id,version,topic)
        SELECT tenant_id,project_id,$1,operation_id,version,topic FROM orion.outbox WHERE id=$2",
            &[&Uuid::now_v7(), &claim.event.id],
        )
        .unwrap_err();
    assert_eq!(err.code(), Some(&SqlState::UNIQUE_VIOLATION));
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn late_reconciliation_cannot_resurrect_cancelled_running_uncertain_or_unfenced_work() -> Result<()>
{
    let db = Fixture::new();
    let pool = db.pool(1);
    for case in ["cancel", "running", "uncertain", "fence"] {
        let scope = Scope {
            project: ProjectId::generate(),
            ..db.scope
        };
        db.provision(scope);
        let op = submit(&pool, scope)?;
        let mut claim = pool.claim(scope)?.unwrap();
        if claim.event.topic == Topic::Audit {
            assert_eq!(pool.consume(claim)?, Delivery::Applied);
            pool.acknowledge(claim)?;
            claim = pool.claim(scope)?.unwrap();
        }
        assert_eq!(claim.event.topic, Topic::Reconcile);
        match case {
            "cancel" => {
                pool.transaction(scope, |r| {
                    r.request(op.resource_id, Kind::Delete, ResourceVersion::FIRST, 11)
                })?;
            }
            "fence" => {
                let project = Uuid::parse_str(&scope.project.to_string()[4..]).unwrap();
                db.owner()
                    .execute(
                        "UPDATE orion.sandboxes SET fencing_token=2 WHERE project_id=$1",
                        &[&project],
                    )
                    .unwrap();
            }
            _ => {
                pool.transaction(scope, |r| r.advance(op.id, Event::Dispatch, 11))?;
                if case == "uncertain" {
                    pool.transaction(scope, |r| r.advance(op.id, Event::Uncertain, 12))?;
                }
            }
        }
        let before = pool.transaction(scope, |r| r.operation(op.id))?;
        assert_eq!(pool.consume(claim)?, Delivery::Superseded);
        assert_eq!(pool.consume(claim)?, Delivery::Duplicate);
        pool.acknowledge(claim)?;
        // Audit history still arrives. A replacement delete gets its own work.
        while let Some(delivery) = dispatch_once(&pool, scope)? {
            assert_eq!(delivery, Delivery::Applied);
        }
        assert_eq!(pool.transaction(scope, |r| r.operation(op.id))?, before);
    }
    let mut owner = db.owner();
    let count = |c: &mut Client, sql| c.query_one(sql, &[]).unwrap().get::<_, i64>(0);
    assert_eq!(
        count(
            &mut owner,
            "SELECT count(*) FROM orion.inbox WHERE superseded"
        ),
        4
    );
    assert_eq!(
        count(
            &mut owner,
            "SELECT count(*) FROM orion.inbox WHERE topic=2 AND NOT superseded"
        ),
        1
    );
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn ordered_history_is_scoped_bounded_and_independent_of_delivery_order() -> Result<()> {
    let db = Fixture::new();
    let s = db.scope;
    let pool = db.pool(1);
    let op = submit(&pool, s)?;
    let pending = pool.claim(s)?.unwrap();
    assert_eq!(submit(&pool, s)?, op);
    pool.transaction(s, |r| r.advance(op.id, Event::Dispatch, 10))?;
    pool.transaction(s, |r| {
        r.advance(op.id, Event::Failure(Code::Unavailable), 10)
    })?;
    while dispatch_once(&pool, s)?.is_some() {}
    pool.consume(pending)?;
    pool.acknowledge(pending)?;
    let page = |scope, after, limit| pool.transaction(scope, |r| r.history(op.id, after, limit));
    for n in [0, 257] {
        assert_eq!(page(s, 0, n), Err(Code::InvalidArgument));
    }
    let first = page(s, 0, 2)?;
    assert_eq!(first.len(), 2);
    assert_eq!(first[0].reason, Reason::Pending);
    assert_eq!(first[1].reason, Reason::Replay);
    let last = page(s, first[1].sequence, 256)?;
    assert_eq!(last.len(), 2);
    assert_eq!(last[0].reason, Reason::Dispatch);
    assert_eq!(last[1].reason, Reason::Failure);
    assert_eq!(last[1].error, Some(Code::Unavailable));
    assert_eq!(last[1].state, State::Failed);
    assert_eq!(last[1].sequence, 4);
    assert!(page(s, 4, 1)?.is_empty());
    let sibling = Scope {
        project: ProjectId::generate(),
        ..s
    };
    db.provision(sibling);
    assert_eq!(page(sibling, 0, 1), Err(Code::NotFound));
    assert_eq!(pool.claim(sibling)?, None);
    let versions: Vec<i64> = db
        .owner()
        .query(
            "SELECT version FROM orion.inbox WHERE topic=1 ORDER BY version",
            &[],
        )
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(versions, [1, 3, 4]);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn new_tables_enforce_scope_without_application_filters_or_trusted_foreign_ids() -> Result<()> {
    let db = Fixture::new();
    let s = db.scope;
    let pool = db.pool(1);
    let sibling = Scope {
        project: ProjectId::generate(),
        ..s
    };
    let foreign = Scope {
        org: OrganizationId::generate(),
        project: ProjectId::generate(),
    };
    for scope in [s, sibling, foreign] {
        db.provision(scope);
        submit(&pool, scope)?;
        for _ in 0..2 {
            assert_eq!(dispatch_once(&pool, scope)?, Some(Delivery::Applied));
        }
    }
    let mut client = db.limited();
    let mut tx = client.transaction().unwrap();
    let project = &s.project.to_string()[4..];
    tx.query_one(
        "SELECT set_config('orion.tenant_id',$1,true),set_config('orion.project_id',$2,true)",
        &[&&s.org.to_string()[4..], &project],
    )
    .unwrap();
    let tables = [
        ("idempotency_keys", 1),
        ("operation_events", 1),
        ("outbox", 2),
        ("inbox", 2),
    ];
    for (table, n) in tables {
        let rows = tx
            .query(&format!("SELECT project_id::text FROM orion.{table}"), &[])
            .unwrap();
        assert_eq!(rows.len(), n);
        assert!(rows.iter().all(|row| row.get::<_, String>(0) == project));
    }
    tx.commit().unwrap();
    for (table, _) in tables {
        assert!(
            client
                .query(&format!("SELECT * FROM orion.{table}"), &[])
                .unwrap()
                .is_empty()
        );
    }
    let mut owner = db.owner();
    let err = owner.execute("INSERT INTO orion.operation_events
        (tenant_id,project_id,operation_id,sequence,reason,state)
        SELECT tenant_id,$1,operation_id,2,'replay',1 FROM orion.operation_events WHERE project_id=$2",
        &[&Uuid::parse_str(&sibling.project.to_string()[4..]).unwrap(),&Uuid::parse_str(project).unwrap()]
    ).unwrap_err();
    assert_eq!(err.code(), Some(&SqlState::FOREIGN_KEY_VIOLATION));
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn expiry_while_waiting_for_sandbox_cannot_create_a_receipt() -> Result<()> {
    let db = Fixture::new();
    let pool = db.pool(1);
    submit(&pool, db.scope)?;
    let mut work = pool.claim(db.scope)?.unwrap();
    if work.event.topic == Topic::Audit {
        work = pool.claim(db.scope)?.unwrap();
    }
    assert_eq!(work.event.topic, Topic::Reconcile);

    let mut owner = db.owner();
    owner
        .execute(
            "UPDATE orion.outbox SET lease_until=clock_timestamp()+interval '500 milliseconds'
                   WHERE id=$1",
            &[&work.event.id],
        )
        .unwrap();
    let mut lock = owner.transaction().unwrap();
    lock.query_one("SELECT id FROM orion.sandboxes FOR UPDATE", &[])
        .unwrap();
    let result = std::thread::scope(|threads| {
        let consumer = threads.spawn(|| pool.consume(work));
        // Use the server's own lease deadline, below the two-second lock timeout.
        lock.query_one("SELECT pg_sleep(greatest(0,extract(epoch FROM lease_until-clock_timestamp()))::double precision)
            FROM orion.outbox WHERE id=$1", &[&work.event.id]).unwrap();
        lock.commit().unwrap();
        consumer.join().unwrap()
    });
    assert_eq!(result, Err(Code::StaleFence));
    assert!(
        owner
            .query("SELECT * FROM orion.inbox", &[])
            .unwrap()
            .is_empty()
    );
    let next = pool.claim(db.scope)?.unwrap();
    assert_eq!(next.event, work.event);
    assert_eq!(pool.consume(next)?, Delivery::Applied);
    pool.acknowledge(next)
}
