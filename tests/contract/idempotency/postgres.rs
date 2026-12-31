//! The persistent adapter must retain the in-memory API's retry semantics.
use super::*;
use orion_application::{IdempotencyKey, Mutation, Principal};
use orion_errors::Result;
use orion_state_machine::Event;
use std::{sync::mpsc, thread, time::Duration};

const KEY: &str = "retry.key-0123456789_abcdefghijk";
const IMAGE: Option<[u8; 32]> = Some([1; 32]);

fn actor(scope: Scope) -> Principal {
    Principal {
        scope,
        identity: u64::MAX,
    }
}

fn create() -> Mutation {
    Mutation::Create(lifecycle::spec())
}

fn delete(target: SandboxId, version: ResourceVersion) -> Mutation {
    Mutation::Change {
        target,
        kind: Kind::Delete,
        version,
    }
}

#[track_caller]
pub(super) fn counts(db: &Fixture, sandboxes: i64, operations: i64, events: i64, outbox: i64) {
    let row = db
        .owner()
        .query_one(
            "SELECT (SELECT count(*) FROM orion.sandboxes),
                (SELECT count(*) FROM orion.sandbox_operations),
                (SELECT count(*) FROM orion.idempotency_keys),
                (SELECT count(*) FROM orion.operation_events),
                (SELECT count(*) FROM orion.outbox)",
            &[],
        )
        .unwrap();
    // In these tests each operation originates from a keyed submission.
    let actual: [i64; 5] = std::array::from_fn(|i| row.get(i));
    assert_eq!(actual, [sandboxes, operations, operations, events, outbox]);
}

#[test]
fn v1_storage_hashes_are_stable_across_releases() -> Result<()> {
    // Frozen v1 encodings. Any change requires a migration or read fallback.
    let p = actor(Scope {
        org: OrganizationId::generate(),
        project: ProjectId::generate(),
    });
    let sample = Mutation::Create(SandboxSpec::new(
        RuntimeProfile::Flash,
        "flash.v2".into(),
        Limits::new(500, 128)?,
        vec![Capability::Script, Capability::DurableCheckpoint],
        Labels::from([("stage".into(), "integration".into())]),
    )?);
    let (key, create_hash) = IdempotencyKey::for_action(p, KEY, &sample)?;
    let change = delete(
        "sbx_01234567-89ab-7def-8abc-0123456789ab".parse()?,
        ResourceVersion::new(7)?,
    );
    let (_, delete_hash) = IdempotencyKey::for_action(p, KEY, &change)?;
    let hex = |bytes: [u8; 32]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    assert_eq!(
        hex(key.digest()),
        "919ca273631d129524a72b9c5a8e66ec4b85c26a6be411e843a8dde0153a8365"
    );
    assert_eq!(
        hex(create_hash),
        "e01ecb1591efde45473579a4269a11eb4f9b7d252f70fdda2ae73bbf046640a0"
    );
    assert_eq!(
        hex(delete_hash),
        "bc8701ef70a1085a87f9c050cd515a713158bedd08ed76f76eba001ddf828a3d"
    );
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn canonical_request_and_key_digests_survive_resolution_changes() -> Result<()> {
    let db = Fixture::new();
    let p = actor(db.scope);
    let pool = db.pool(1);
    let op = pool.transaction(db.scope, |r| r.submit(p, KEY, &create(), IMAGE, 10))?;
    let reordered = Mutation::Create(SandboxSpec::new(
        RuntimeProfile::Flash,
        "flash.v2".into(),
        Limits::new(500, 128)?,
        vec![Capability::DurableCheckpoint, Capability::Script],
        Labels::from([("stage".into(), "integration".into())]),
    )?);
    let replay = pool.transaction(db.scope, |r| {
        r.submit(p, KEY, &reordered, Some([2; 32]), 20)
    })?;
    assert_eq!(replay, op);
    let stored = pool.transaction(db.scope, |r| r.get(op.resource_id))?;
    assert_eq!(Some(stored.template_digest), IMAGE);
    let (key, hash) = IdempotencyKey::for_action(p, KEY, &create())?;
    let mut owner = db.owner();
    let row = owner
        .query_one(
            "SELECT key_digest, request_hash, operation_id FROM orion.idempotency_keys",
            &[],
        )
        .unwrap();
    assert_eq!(row.get::<_, Vec<u8>>(0), key.digest());
    assert_eq!(row.get::<_, Vec<u8>>(1), hash);
    assert_eq!(format!("op_{}", row.get::<_, Uuid>(2)), op.id.to_string());
    // Check both text and the hexadecimal representation of stored binary values.
    for table in ["idempotency_keys", "operation_events", "outbox"] {
        let sql = format!(
            "SELECT count(*) FROM orion.{table} t
            WHERE strpos(to_jsonb(t)::text, $1) > 0
               OR strpos(to_jsonb(t)::text, encode(convert_to($1,'UTF8'),'hex')) > 0"
        );
        let raw: i64 = owner.query_one(&sql, &[&KEY]).unwrap().get(0);
        assert_eq!(raw, 0);
    }
    counts(&db, 1, 1, 2, 2);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn full_actor_and_scope_partition_keys_on_a_reused_connection() -> Result<()> {
    let db = Fixture::new();
    let pool = db.pool(1);
    let p = actor(db.scope);
    let sibling = Scope {
        project: ProjectId::generate(),
        ..db.scope
    };
    let foreign = Scope {
        org: OrganizationId::generate(),
        project: ProjectId::generate(),
    };
    db.provision(sibling);
    db.provision(foreign);
    let mut ids = std::collections::BTreeSet::new();
    for principal in [
        p,
        Principal {
            identity: u64::MAX >> 1,
            ..p
        },
        actor(sibling),
        actor(foreign),
    ] {
        let call =
            |scope| pool.transaction(scope, |r| r.submit(principal, KEY, &create(), IMAGE, 10));
        let op = call(principal.scope)?;
        assert!(ids.insert(op.resource_id));
        assert_eq!(call(principal.scope)?, op);
        if principal.scope != db.scope {
            assert_eq!(call(db.scope), Err(Code::Forbidden));
        }
    }
    counts(&db, 4, 4, 8, 8);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn route_target_and_if_match_distinguish_mutations_before_state_checks() -> Result<()> {
    let db = Fixture::new();
    let p = actor(db.scope);
    let pool = db.pool(1);
    let submit = |key: &str, action: Mutation, image, now| {
        pool.transaction(db.scope, |r| r.submit(p, key, &action, image, now))
    };
    let first = ResourceVersion::FIRST;
    let a = submit(KEY, create(), IMAGE, 10)?;
    let b = submit("other-create-key", create(), IMAGE, 10)?;
    for id in [a.resource_id, b.resource_id] {
        let op = submit(KEY, delete(id, first), None, 11)?;
        assert_eq!((op.kind, op.resource_id), (Kind::Delete, id));
        assert_eq!(
            submit("new-deletion-key", delete(id, first), None, 12),
            Err(Code::PreconditionFailed)
        );
        assert_eq!(
            submit(KEY, delete(id, first.next()?), None, 12),
            Err(Code::IdempotencyKeyReused)
        );
        // A different method on this same target reaches the lifecycle check.
        let hibernate = Mutation::Change {
            target: id,
            kind: Kind::Hibernate,
            version: first.next()?,
        };
        assert_eq!(submit(KEY, hibernate, None, 12), Err(Code::Conflict));
        // The original If-Match is now stale. Replaying must still find the same operation.
        assert_eq!(submit(KEY, delete(id, first), None, 12)?, op);
    }
    let cancelled = submit(KEY, create(), IMAGE, 13)?;
    assert_eq!((cancelled.id, cancelled.state), (a.id, State::Cancelled));
    let current = pool.transaction(db.scope, |r| r.operation(a.id))?;
    assert_eq!(cancelled, current);
    // Four pending events, two supersessions and three retries. Only pending work reconciles.
    counts(&db, 2, 4, 9, 10);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn invalid_submissions_never_reserve_a_key() {
    let db = Fixture::new();
    let p = actor(db.scope);
    let pool = db.pool(1);
    let invalid = |key: &str, action: Mutation, image| {
        assert_eq!(
            pool.transaction(db.scope, |r| r.submit(p, key, &action, image, 10)),
            Err(Code::InvalidArgument)
        );
    };
    for key in ["", "012345678901234", "bad.test key.0000", &"z".repeat(129)] {
        invalid(key, create(), IMAGE);
    }
    let target = SandboxId::generate();
    let version = ResourceVersion::FIRST;
    invalid(KEY, create(), None);
    invalid(KEY, delete(target, version), IMAGE);
    invalid(
        KEY,
        Mutation::Change {
            target,
            kind: Kind::Create,
            version,
        },
        None,
    );
    counts(&db, 0, 0, 0, 0);
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn rollback_and_failed_reconcile_enqueue_leave_no_partial_submission() -> Result<()> {
    let db = Fixture::new();
    let p = actor(db.scope);
    let pool = db.pool(1);
    let result = pool.transaction(db.scope, |r| {
        r.submit(p, KEY, &create(), IMAGE, 10)?;
        Err::<(), _>(Code::Cancelled)
    });
    assert_eq!(result, Err(Code::Cancelled));
    counts(&db, 0, 0, 0, 0);
    let mut owner = db.owner();
    owner
        .batch_execute("ALTER TABLE orion.outbox ADD CONSTRAINT reject_work CHECK (topic <> 2)")
        .unwrap();
    let result = pool.transaction(db.scope, |r| {
        assert_eq!(
            r.submit(p, KEY, &create(), IMAGE, 11),
            Err(Code::InvalidArgument)
        );
        Ok(())
    });
    assert_eq!(result, Err(Code::InvalidArgument));
    counts(&db, 0, 0, 0, 0);
    owner
        .batch_execute("ALTER TABLE orion.outbox DROP CONSTRAINT reject_work")
        .unwrap();
    let op = pool.transaction(db.scope, |r| r.submit(p, KEY, &create(), IMAGE, 12))?;
    assert_eq!(op.created_at, 12);
    counts(&db, 1, 1, 1, 2);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn concurrent_duplicate_and_conflicting_bodies_have_one_effect_each() -> Result<()> {
    let db = Fixture::new();
    let pool = db.pool(2);
    let p = actor(db.scope);
    let race = |key: &str, other: Mutation| {
        // Both connections must be checked out before either caller can submit.
        let run = |action: Mutation, tx: mpsc::Sender<()>, rx: mpsc::Receiver<()>| {
            pool.transaction(db.scope, |r| {
                tx.send(()).unwrap();
                rx.recv_timeout(Duration::from_secs(5)).unwrap();
                r.submit(p, key, &action, IMAGE, 10)
            })
        };
        thread::scope(|threads| {
            let (a, first) = mpsc::channel();
            let (b, second) = mpsc::channel();
            let left = threads.spawn(|| run(create(), a, second));
            let right = run(other, b, first);
            (left.join().unwrap(), right)
        })
    };
    let (a, b) = race(KEY, create());
    assert_eq!(a?, b?);
    counts(&db, 1, 1, 2, 2);
    let changed = SandboxSpec::new(
        RuntimeProfile::Flash,
        "flash.v2".into(),
        Limits::new(501, 128)?,
        vec![Capability::Script, Capability::DurableCheckpoint],
        Labels::from([("stage".into(), "integration".into())]),
    )?;
    let (a, b) = race("conflicting-body-key", Mutation::Create(changed.clone()));
    let (winner, expected) = match (a, b) {
        (Ok(op), Err(Code::IdempotencyKeyReused)) => (op, lifecycle::spec()),
        (Err(Code::IdempotencyKeyReused), Ok(op)) => (op, changed),
        results => panic!("expected a winner and a conflicting request, got {results:?}"),
    };
    assert_eq!(
        pool.transaction(db.scope, |r| r.get(winner.resource_id))?
            .spec,
        expected
    );
    counts(&db, 2, 2, 3, 4);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn uncertain_replay_adds_history_without_new_delivery() -> Result<()> {
    let db = Fixture::new();
    let p = actor(db.scope);
    let pool = db.pool(1);
    let submit = |now| pool.transaction(db.scope, |r| r.submit(p, KEY, &create(), IMAGE, now));
    let op = submit(10)?;
    pool.transaction(db.scope, |r| r.advance(op.id, Event::Dispatch, 11))?;
    let unknown = pool.transaction(db.scope, |r| r.advance(op.id, Event::Uncertain, 12))?;
    assert_eq!(submit(13)?, unknown);
    assert_eq!(unknown.error, Some(Code::OutcomeUnknown));
    counts(&db, 1, 1, 4, 4);
    let mut owner = db.owner();
    let rows = owner
        .query(
            "SELECT sequence::bigint, reason FROM orion.operation_events ORDER BY sequence",
            &[],
        )
        .unwrap();
    let sequence: Vec<i64> = rows.iter().map(|row| row.get(0)).collect();
    assert_eq!(sequence, [1, 2, 3, 4]);
    assert_eq!(rows[3].get::<_, String>(1), "replay");
    let rows = owner
        .query(
            "SELECT topic::int, version::bigint FROM orion.outbox ORDER BY topic,version",
            &[],
        )
        .unwrap();
    let deliveries: Vec<(i32, i64)> = rows.iter().map(|row| (row.get(0), row.get(1))).collect();
    assert_eq!(deliveries, [(1, 1), (1, 2), (1, 3), (2, 1)]);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn a_deferred_commit_failure_leaves_the_retry_key_available() -> Result<()> {
    let db = Fixture::new();
    let pool = db.pool(1);
    let principal = actor(db.scope);
    let mut owner = db.owner();
    // The repository sees success for every statement. Only COMMIT can
    // discover that the required approval row is absent in this fixture.
    owner
        .batch_execute(
            "CREATE TABLE required_approvals (id uuid PRIMARY KEY);
        ALTER TABLE orion.idempotency_keys ADD CONSTRAINT require_approval
        FOREIGN KEY (operation_id) REFERENCES required_approvals(id)
        DEFERRABLE INITIALLY DEFERRED",
        )
        .unwrap();
    let mut staged = None;
    let result = pool.transaction(db.scope, |r| {
        staged = Some(r.submit(principal, KEY, &create(), IMAGE, 10)?);
        Ok(())
    });
    assert!(staged.is_some());
    assert_eq!(result, Err(Code::NotFound));
    counts(&db, 0, 0, 0, 0);
    owner
        .batch_execute("ALTER TABLE orion.idempotency_keys DROP CONSTRAINT require_approval")
        .unwrap();
    let retry = pool.transaction(db.scope, |r| r.submit(principal, KEY, &create(), IMAGE, 11))?;
    assert_ne!(staged.unwrap().id, retry.id);
    counts(&db, 1, 1, 1, 2);
    Ok(())
}
