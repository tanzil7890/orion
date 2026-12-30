//! Simulate process loss immediately after committing a write or consumer effect.
use super::*;
use orion_application::{Mutation, Principal};
use orion_errors::Result;
use orion_eventing::{Delivery, Event, Outbox, Topic, dispatch_once};
use std::process::{self, Command};

fn submit(db: &Fixture, pool: &Pool, now: u64) -> Result<Operation> {
    let actor = Principal {
        scope: db.scope,
        identity: 7,
    };
    pool.transaction(db.scope, |r| {
        r.submit(
            actor,
            "restart-test-key",
            &Mutation::Create(lifecycle::spec()),
            Some([3; 32]),
            now,
        )
    })
}

const CHILD: &str = "ORION_TEST_REPLAY_DB";

fn child_fixture() -> Result<Option<Fixture>> {
    let Ok(name) = env::var(CHILD) else {
        return Ok(None);
    };
    // Reconstruct the test-only role from a UUID before using Fixture::limited.
    let id = Uuid::parse_str(name.strip_prefix("test_").unwrap()).unwrap();
    Ok(Some(Fixture {
        name: format!("test_{}", id.simple()),
        scope: Scope {
            org: env::var("ORION_TEST_REPLAY_ORG").unwrap().parse()?,
            project: env::var("ORION_TEST_REPLAY_PROJECT").unwrap().parse()?,
        },
    }))
}

fn run_to_exit(db: &Fixture, test: &str) {
    let child = Command::new(env::current_exe().unwrap())
        .args(["--ignored", "--exact", test])
        .env(CHILD, &db.name)
        .env("ORION_TEST_REPLAY_ORG", db.scope.org.to_string())
        .env("ORION_TEST_REPLAY_PROJECT", db.scope.project.to_string())
        .output()
        .unwrap();
    assert_eq!(child.status.code(), Some(87), "child failed: {child:?}");
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn replay_after_commit_without_response() -> Result<()> {
    if let Some(db) = child_fixture()? {
        let pool = db.pool(1);
        submit(&db, &pool, 10)?;
        // No operation ID is communicated and the pool never unwinds.
        process::exit(87);
    }
    let db = Fixture::new();
    run_to_exit(&db, "replay::replay_after_commit_without_response");

    // Record the actual committed identifiers before retrying from a fresh pool.
    idempotency::counts(&db, 1, 1, 1, 2);
    let row = db
        .owner()
        .query_one("SELECT id,sandbox_id FROM orion.sandbox_operations", &[])
        .unwrap();
    let expected = Operation::pending(
        format!("op_{}", row.get::<_, Uuid>(0)).parse()?,
        format!("sbx_{}", row.get::<_, Uuid>(1)).parse()?,
        Kind::Create,
        10,
    );
    assert_eq!(submit(&db, &db.pool(1), 20)?, expected);
    idempotency::counts(&db, 1, 1, 2, 2);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn replay_after_consumer_commit_without_acknowledgment() -> Result<()> {
    if let Some(db) = child_fixture()? {
        let pool = db.pool(1);
        let claim = pool.claim(db.scope)?.unwrap();
        assert_eq!(pool.consume(claim)?, Delivery::Applied);
        process::exit(87);
    }
    let db = Fixture::new();
    let op = submit(&db, &db.pool(1), 10)?;
    run_to_exit(
        &db,
        "replay::replay_after_consumer_commit_without_acknowledgment",
    );

    // Expire just the abandoned claim. The joined inbox row proves the effect committed.
    let mut owner = db.owner();
    let row = owner
        .query_one(
            "UPDATE orion.outbox o SET lease_until=clock_timestamp()-interval '1 second'
             FROM orion.inbox i WHERE i.tenant_id=o.tenant_id AND i.project_id=o.project_id
             AND i.event_id=o.id AND o.token IS NOT NULL
             RETURNING o.id, o.token, o.topic",
            &[],
        )
        .unwrap();
    let original = Event {
        id: row.get(0),
        scope: db.scope,
        operation: op.id,
        version: 1,
        topic: match row.get::<_, i16>(2) {
            1 => Topic::Audit,
            2 => Topic::Reconcile,
            other => panic!("unknown topic {other}"),
        },
    };
    let pool = db.pool(1);
    let retry = pool.claim(db.scope)?.unwrap();
    assert_eq!(retry.event, original);
    assert_ne!(retry.token, row.get::<_, Uuid>(1));
    assert_eq!(pool.consume(retry)?, Delivery::Duplicate);
    pool.acknowledge(retry)?;
    assert_eq!(dispatch_once(&pool, db.scope)?, Some(Delivery::Applied));
    assert_eq!(dispatch_once(&pool, db.scope)?, None);
    let completed: i64 = owner
        .query_one(
            "SELECT count(DISTINCT i.topic) FROM orion.inbox i
             JOIN orion.outbox o ON i.tenant_id=o.tenant_id AND i.project_id=o.project_id
             AND i.event_id=o.id WHERE o.delivered_at IS NOT NULL",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(completed, 2);
    Ok(())
}
