//! Expand a populated package 24 database without inventing historical work.
use crate::{Fixture, lifecycle};
use orion_domain::{Kind, Operation, State};
use orion_errors::Code;
use orion_state_machine::Event;
use orion_store::{LATEST, Pool, migrate};
use postgres::Client;
use serde_json::json;
use uuid::Uuid;

// Use only the v2 columns. A current repository would require newer migrations.
pub(super) fn seed_v2(owner: &mut Client, completed: bool) -> (Uuid, Operation) {
    let sandbox = Uuid::now_v7();
    let id = Uuid::now_v7();
    let (name, phase, observed, version, state) = if completed {
        ("completed", 4_i16, 1_i64, 4_i64, 3_i16)
    } else {
        ("pending", 1_i16, 0_i64, 1_i64, 1_i16)
    };
    let status = json!({
        "phase": if completed { "ready" } else { "pending" },
        "observed_generation": completed.then_some(1),
        "conditions": []
    });
    let inserted = owner
        .execute(
            "WITH seeded AS (
            INSERT INTO orion.sandboxes
              (tenant_id, project_id, id, name, spec, status, desired_state, phase, generation,
               observed_generation, resource_version, fencing_token, runtime_profile,
               template_digest, created_at, updated_at)
            SELECT tenant_id, id, $1, $2, $3, $4, 1, $5, 1, $6, $7, 1, 2, $8, 'epoch', 'epoch'
            FROM orion.projects RETURNING tenant_id, project_id, id
         )
         INSERT INTO orion.sandbox_operations
           (tenant_id, project_id, id, sandbox_id, generation, fencing_token,
            kind, state, created_at, updated_at)
         SELECT tenant_id, project_id, $9, id, 1, 1, 1, $10, 'epoch', 'epoch' FROM seeded",
            &[
                &sandbox,
                &name,
                &json!(lifecycle::spec()),
                &status,
                &phase,
                &observed,
                &version,
                &vec![7_u8; 32],
                &id,
                &state,
            ],
        )
        .unwrap();
    assert_eq!(inserted, 1);
    let mut op = Operation::pending(
        format!("op_{id}").parse().unwrap(),
        format!("sbx_{sandbox}").parse().unwrap(),
        Kind::Create,
        0,
    );
    if completed {
        op.state = State::Succeeded;
    }
    (id, op)
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn v2_upgrade_preserves_operations_without_replaying_them() {
    let db = Fixture::at(2);
    let mut owner = db.owner();
    let (pending_id, pending) = seed_v2(&mut owner, false);
    let (completed_id, completed) = seed_v2(&mut owner, true);
    let prior = owner
        .prepare(
            "SELECT o.id, o.state, s.name, s.status->>'phase'
         FROM orion.sandbox_operations o JOIN orion.sandboxes s
           ON (o.tenant_id,o.project_id,o.sandbox_id) = (s.tenant_id,s.project_id,s.id)
         ORDER BY s.name",
        )
        .unwrap();
    let read_v2 = |client: &mut Client| {
        client
            .query(&prior, &[])
            .unwrap()
            .into_iter()
            .map(|row| {
                (
                    row.get::<_, Uuid>(0),
                    row.get::<_, i16>(1),
                    row.get::<_, String>(2),
                    row.get::<_, String>(3),
                )
            })
            .collect::<Vec<_>>()
    };
    let before = read_v2(&mut owner);
    assert_eq!(
        before,
        [
            (completed_id, 3, "completed".to_owned(), "ready".to_owned()),
            (pending_id, 1, "pending".to_owned(), "pending".to_owned()),
        ]
    );
    migrate(&mut owner, LATEST).unwrap();
    db.grant_events();
    db.grant_pages();
    assert_eq!(read_v2(&mut owner), before);
    let pool = db.pool(1);
    for op in [&pending, &completed] {
        assert_eq!(
            &pool.transaction(db.scope, |r| r.operation(op.id)).unwrap(),
            op
        );
    }
    for table in ["operation_events", "outbox", "inbox", "idempotency_keys"] {
        assert!(
            owner
                .query(&format!("SELECT 1 FROM orion.{table}"), &[])
                .unwrap()
                .is_empty(),
            "unexpected backfill of {table}"
        );
    }

    let dispatch = |id| pool.transaction(db.scope, |r| r.advance(id, Event::Dispatch, 10));
    assert_eq!(dispatch(completed.id), Err(Code::Conflict));
    assert_eq!(dispatch(pending.id).unwrap().state, State::Running);
    assert_eq!(dispatch(pending.id), Err(Code::Conflict));
    assert_eq!(
        pool.transaction(db.scope, |r| r.operation(completed.id))
            .unwrap(),
        completed
    );

    let events = owner
        .query(
            "SELECT operation_id, reason, sequence, state FROM orion.operation_events ORDER BY sequence",
            &[],
        )
        .unwrap();
    assert_eq!(events.len(), 2);
    for (row, (reason, ordinal)) in events
        .iter()
        .zip([("imported", 1_i16), ("dispatch", 2_i16)])
    {
        assert_eq!(row.get::<_, Uuid>(0), pending_id);
        assert_eq!(row.get::<_, String>(1), reason);
        assert_eq!(row.get::<_, i64>(2), i64::from(ordinal));
        assert_eq!(row.get::<_, i16>(3), ordinal);
    }
    let audit = owner
        .query_one(
            "SELECT o.operation_id, o.topic, e.reason, o.delivered_at IS NULL AND o.token IS NULL
         FROM orion.outbox o LEFT JOIN orion.operation_events e
           ON (o.tenant_id, o.project_id, o.operation_id, o.version)
            = (e.tenant_id, e.project_id, e.operation_id, e.sequence)",
            &[],
        )
        .unwrap();
    assert_eq!(audit.get::<_, Uuid>(0), pending_id);
    assert_eq!(audit.get::<_, i16>(1), 1);
    assert_eq!(audit.get::<_, String>(2), "dispatch");
    assert!(audit.get::<_, bool>(3));
    assert!(
        owner
            .query("SELECT 1 FROM orion.idempotency_keys", &[])
            .unwrap()
            .is_empty()
    );
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn immutable_fields_and_database_timestamps_reject_excess_grants() {
    let db = Fixture::new();
    let mut owner = db.owner();
    for (action, table, column) in [
        ("UPDATE", "operation_events", "sequence"),
        ("UPDATE", "idempotency_keys", "request_hash"),
        ("UPDATE", "outbox", "topic"),
        ("UPDATE", "inbox", "event_id"),
        ("INSERT", "outbox", "delivered_at"),
        ("INSERT", "operation_events", "recorded_at"),
        ("INSERT", "inbox", "received_at"),
    ] {
        let grant = format!("{action} ({column}) ON orion.{table}");
        owner
            .batch_execute(&format!("GRANT {grant} TO {}", db.name))
            .unwrap();
        assert_eq!(
            Pool::new(vec![db.limited()]).err(),
            Some(Code::Forbidden),
            "{grant}"
        );
        owner
            .batch_execute(&format!("REVOKE {grant} FROM {}", db.name))
            .unwrap();
        // Prove each refusal depends on the single grant under test.
        assert!(Pool::new(vec![db.limited()]).is_ok());
    }
}
