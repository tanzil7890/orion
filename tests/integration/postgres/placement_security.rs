//! Keep placement authority separate from ordinary metadata and retry access.
use super::placement::{needs, node};
use super::reservation::{ONE, accounting};
use super::*;
use orion_application::{IdempotencyKey, Mutation, Principal};
use orion_errors::Result;
use orion_store::register_node;

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn scheduler_requires_a_distinct_least_privilege_role() {
    let db = Fixture::new();
    assert_eq!(
        Pool::new(vec![db.scheduling()]).err(),
        Some(Code::Forbidden)
    );
    assert_eq!(
        Pool::scheduler(vec![db.limited()]).err(),
        Some(Code::Forbidden)
    );
    for (mut client, allowed) in [(db.limited(), false), (db.scheduling(), true)] {
        for table in ["sandboxes", "sandbox_operations"] {
            let can_fence: bool = client
                .query_one(
                    "SELECT has_column_privilege($1::text, 'fencing_token', 'UPDATE')",
                    &[&format!("orion.{table}")],
                )
                .unwrap()
                .get(0);
            assert_eq!(can_fence, allowed, "{table}");
        }
    }

    let mut owner = db.owner();
    let scheduler = format!("{}_scheduler", db.name);
    for grant in [
        "UPDATE (memory_mib) ON orion.placement_nodes",
        "UPDATE (fencing_token) ON orion.sandbox_leases",
        "INSERT (created_at) ON orion.sandbox_leases",
        "INSERT (checkpoint) ON orion.sandbox_leases",
        "INSERT (retained_disk) ON orion.sandbox_leases",
        "UPDATE (stored) ON orion.sandbox_leases",
    ] {
        owner
            .batch_execute(&format!("GRANT {grant} TO {scheduler}"))
            .unwrap();
        assert_eq!(
            Pool::scheduler(vec![db.scheduling()]).err(),
            Some(Code::Forbidden),
            "{grant}"
        );
        owner
            .batch_execute(&format!("REVOKE {grant} FROM {scheduler}"))
            .unwrap();
        assert!(Pool::scheduler(vec![db.scheduling()]).is_ok());
    }
}

// Omit all tenant predicates so the check depends on database row security.
fn visible_leases(client: &mut Client, scope: Scope) -> Vec<Uuid> {
    let mut tx = client.transaction().unwrap();
    tx.query_one(
        "SELECT set_config('orion.tenant_id',$1,true), set_config('orion.project_id',$2,true)",
        &[
            &&scope.org.to_string()[4..],
            &&scope.project.to_string()[4..],
        ],
    )
    .unwrap();
    let rows = tx
        .query("SELECT id FROM orion.sandbox_leases", &[])
        .unwrap();
    tx.commit().unwrap();
    rows.into_iter().map(|r| r.get(0)).collect()
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn reservation_and_release_are_scoped_even_on_reused_sessions() -> Result<()> {
    let db = Fixture::new();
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
    let wrong_org = Scope {
        org: foreign.org,
        ..db.scope
    };
    let others = [sibling, foreign, wrong_org];
    register_node(&mut db.owner(), &node(ONE))?;
    let app = db.pool(1);
    let scheduler = db.scheduler(1);
    let op = app.transaction(db.scope, |r| {
        r.create(&super::placement::spec(), [3; 32], 10)
    })?;
    assert_eq!(
        app.transaction(db.scope, |r| r.reserve(op.id, &needs()))
            .err(),
        Some(Code::Forbidden)
    );
    for scope in others {
        assert_eq!(
            scheduler
                .transaction(scope, |r| r.reserve(op.id, &needs()))
                .err(),
            Some(Code::NotFound)
        );
    }
    let lease = scheduler
        .transaction(db.scope, |r| r.reserve(op.id, &needs()))?
        .lease;
    let mut session = db.scheduling();
    assert_eq!(visible_leases(&mut session, db.scope), [lease.id]);
    for scope in others {
        assert!(visible_leases(&mut session, scope).is_empty());
        assert_eq!(
            scheduler.transaction(scope, |r| r.release(lease)),
            Err(Code::NotFound)
        );
    }
    assert!(
        session
            .query("SELECT id FROM orion.sandbox_leases", &[])
            .unwrap()
            .is_empty()
    );
    accounting(&db, 1);
    scheduler.transaction(db.scope, |r| r.release(lease))?;
    accounting(&db, 0);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn v3_upgrade_preserves_pending_work_and_does_not_infer_leases() -> Result<()> {
    let db = Fixture::at(3);
    let mut owner = db.owner();
    let (id, op) = upgrade::seed_v2(&mut owner, false);
    let actor = Principal {
        scope: db.scope,
        identity: 81,
    };
    let action = Mutation::Create(lifecycle::spec());
    let retry = "placement-upgrade-v3";
    let (key, hash) = IdempotencyKey::for_action(actor, retry, &action)?;
    owner
        .execute(
            "INSERT INTO orion.idempotency_keys
          (tenant_id,project_id,actor,kind,key_digest,request_hash,operation_id)
         SELECT tenant_id,project_id,$1,kind,$2,$3,id FROM orion.sandbox_operations WHERE id=$4",
            &[
                &&actor.identity.to_be_bytes()[..],
                &&key.digest()[..],
                &&hash[..],
                &id,
            ],
        )
        .unwrap();
    owner.execute(
        "INSERT INTO orion.operation_events (tenant_id,project_id,operation_id,sequence,reason,state)
         SELECT tenant_id,project_id,id,1,'pending',state FROM orion.sandbox_operations WHERE id=$1",
        &[&id],
    ).unwrap();
    for topic in [1_i16, 2] {
        owner
            .execute(
                "INSERT INTO orion.outbox (tenant_id,project_id,id,operation_id,version,topic)
             SELECT tenant_id,project_id,$1,id,1,$2 FROM orion.sandbox_operations WHERE id=$3",
                &[&Uuid::now_v7(), &topic, &id],
            )
            .unwrap();
    }
    let prior = owner.prepare(
        "SELECT id FROM orion.outbox WHERE operation_id=$1 AND delivered_at IS NULL ORDER BY topic"
    ).unwrap();
    let pending = |c: &mut Client| {
        c.query(&prior, &[&id])
            .unwrap()
            .into_iter()
            .map(|r| r.get::<_, Uuid>(0))
            .collect::<Vec<_>>()
    };
    let original = pending(&mut owner);
    assert_eq!(original.len(), 2);
    migrate(&mut owner, LATEST)?;
    db.grant_scheduler();
    db.grant_pages();
    assert_eq!(pending(&mut owner), original);
    idempotency::counts(&db, 1, 1, 1, 2);
    let pool = db.pool(1);
    let replay = pool.transaction(db.scope, |r| {
        r.submit(actor, retry, &action, Some([3; 32]), 20)
    })?;
    assert_eq!(replay, op);
    idempotency::counts(&db, 1, 1, 2, 2);
    let saved = pool.transaction(db.scope, |r| r.get(op.resource_id))?;
    let unassigned: bool = owner.query_one(
        "SELECT assignment_generation IS NULL AND assigned_node_id IS NULL AND assigned_region IS NULL
         FROM orion.sandboxes", &[],
    ).unwrap().get(0);
    assert!(unassigned);
    assert_eq!(saved.lifecycle.fence, Fence::FIRST);
    assert_eq!(saved.template_digest, [7; 32]);
    for table in ["placement_nodes", "sandbox_leases"] {
        assert!(
            owner
                .query(&format!("SELECT 1 FROM orion.{table}"), &[])
                .unwrap()
                .is_empty()
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn a_service_cannot_initialize_an_assignment_on_insert() {
    let db = Fixture::new();
    let mut owner = db.owner();
    owner
        .batch_execute(&format!(
            "GRANT INSERT (assigned_node_id) ON orion.sandboxes TO {}",
            db.name
        ))
        .unwrap();
    assert_eq!(Pool::new(vec![db.limited()]).err(), Some(Code::Forbidden));
    assert_eq!(
        Pool::scheduler(vec![db.scheduling()]).err(),
        Some(Code::Forbidden)
    );
}
