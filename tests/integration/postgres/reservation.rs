//! Race independent PostgreSQL sessions against shared hard capacity.
use super::placement::{needs, node};
use super::*;
use orion_errors::Result;
use orion_placement::Resources;
use orion_store::{Lease, register_node};
use std::{sync::mpsc, thread, time::Duration};

pub(super) const ONE: Resources = Resources {
    cpu_millis: 1000,
    memory_mib: 384,
    disk_mib: 5,
    slots: 1,
};
const ROOM: Resources = Resources {
    cpu_millis: 8000,
    memory_mib: 3072,
    disk_mib: 40,
    slots: 8,
};

fn create(pool: &Pool, scope: Scope) -> Result<Operation> {
    pool.transaction(scope, |r| r.create(&super::placement::spec(), [3; 32], 10))
}

fn reserve(pool: &Pool, scope: Scope, id: OperationId) -> Result<Lease> {
    pool.transaction(scope, |r| Ok(r.reserve(id, &needs())?.lease))
}

// Enter every transaction before any contender reserves. A timeout bounds
// the wait even if a worker fails before acquiring its connection.
fn race(pool: &Pool, jobs: &[(Scope, OperationId)]) -> Vec<Result<Lease>> {
    thread::scope(|threads| {
        let (ready, starts) = mpsc::channel::<mpsc::Sender<()>>();
        let workers: Vec<_> = jobs
            .iter()
            .map(|&(scope, id)| {
                let ready = ready.clone();
                threads.spawn(move || {
                    pool.transaction(scope, |r| {
                        let (go, wait) = mpsc::channel();
                        ready.send(go).unwrap();
                        wait.recv_timeout(Duration::from_secs(5)).unwrap();
                        Ok(r.reserve(id, &needs())?.lease)
                    })
                })
            })
            .collect();
        drop(ready);
        let starts: Vec<_> = jobs
            .iter()
            .map(|_| starts.recv_timeout(Duration::from_secs(5)).unwrap())
            .collect();
        for go in starts {
            go.send(()).unwrap();
        }
        workers.into_iter().map(|h| h.join().unwrap()).collect()
    })
}

#[track_caller]
pub(super) fn accounting(db: &Fixture, active: i64) {
    // Each fixture has one node. Check counters, live rows, and both sides
    // of the authority transfer across *all* projects using the schema owner.
    let row = db.owner().query_one(
        "SELECT used_cpu,used_memory,used_disk,used_slots,
                (SELECT count(*) FROM orion.sandbox_leases WHERE released_at IS NULL),
                (SELECT count(*) FROM orion.sandboxes WHERE assigned_node_id IS NOT NULL),
                (SELECT count(*) FROM orion.sandbox_leases l
                 JOIN orion.sandboxes s ON s.tenant_id=l.tenant_id AND s.project_id=l.project_id
                     AND s.id=l.sandbox_id AND s.assigned_node_id=l.node_id
                     AND s.generation=l.generation AND s.fencing_token=l.fencing_token
                     AND s.assignment_generation=l.generation AND s.assigned_region=n.region
                 JOIN orion.sandbox_operations o ON o.tenant_id=l.tenant_id AND o.project_id=l.project_id
                     AND o.id=l.operation_id AND o.sandbox_id=l.sandbox_id
                     AND o.generation=l.generation AND o.fencing_token=l.fencing_token
                 WHERE l.node_id=n.id AND l.released_at IS NULL
                     AND l.cpu_millis=1000 AND l.memory_mib=384 AND l.disk_mib=5)
         FROM orion.placement_nodes n", &[]).unwrap();
    let actual: [i64; 7] = std::array::from_fn(|i| row.get(i));
    assert_eq!(
        actual,
        [
            1000 * active,
            384 * active,
            5 * active,
            active,
            active,
            active,
            active
        ]
    );
}

fn final_capacity(capacity: Resources) -> Result<()> {
    let db = Fixture::new();
    let node = node(capacity);
    register_node(&mut db.owner(), &node)?;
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
    let scopes = [db.scope, db.scope, sibling, foreign];
    let writer = db.pool(1);
    let scheduler = db.scheduler(scopes.len());
    let initial = create(&writer, db.scope)?;
    reserve(&scheduler, db.scope, initial.id)?;
    let mut jobs = Vec::new();
    for scope in scopes {
        jobs.push((scope, create(&writer, scope)?.id));
    }
    let results = race(&scheduler, &jobs);
    let mut winners = 0;
    for ((scope, id), result) in jobs.into_iter().zip(results) {
        let op = writer.transaction(scope, |r| r.operation(id))?;
        let state = writer
            .transaction(scope, |r| r.get(op.resource_id))?
            .lifecycle;
        assert_eq!(state.metadata.generation, Generation::FIRST);
        match result {
            Ok(lease) => {
                winners += 1;
                assert_eq!(
                    (lease.node, lease.operation, lease.sandbox),
                    (node.id, id, op.resource_id)
                );
                assert_eq!(lease.resources, ONE);
                assert_eq!(lease.generation, Generation::FIRST);
                assert_eq!(lease.fence, Fence::FIRST.next()?);
                assert_eq!(state.fence, lease.fence);
            }
            Err(code) => {
                assert_eq!(code, Code::ResourceExhausted);
                assert_eq!(state.fence, Fence::FIRST);
                assert_eq!(state.metadata.resource_version, ResourceVersion::FIRST);
            }
        }
    }
    assert_eq!(winners, 1, "capacity {capacity:?}");
    accounting(&db, 2);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn competing_projects_cannot_overcommit_the_last_slot() -> Result<()> {
    final_capacity(Resources { slots: 2, ..ROOM })
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn competing_projects_cannot_overcommit_cpu() -> Result<()> {
    final_capacity(Resources {
        cpu_millis: 2000,
        ..ROOM
    })
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn competing_projects_cannot_overcommit_memory() -> Result<()> {
    final_capacity(Resources {
        memory_mib: 768,
        ..ROOM
    })
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn competing_projects_cannot_overcommit_disk() -> Result<()> {
    final_capacity(Resources {
        disk_mib: 10,
        ..ROOM
    })
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn one_pending_operation_gets_one_assignment_and_one_fence_increment() -> Result<()> {
    let db = Fixture::new();
    register_node(&mut db.owner(), &node(ROOM))?;
    let writer = db.pool(1);
    let op = create(&writer, db.scope)?;
    let jobs = [(db.scope, op.id); 4];
    let results = race(&db.scheduler(jobs.len()), &jobs);
    let mut winner = None;
    for result in results {
        match result {
            Ok(lease) => assert!(winner.replace(lease).is_none()),
            Err(code) => assert_eq!(code, Code::Conflict),
        }
    }
    let lease = winner.unwrap();
    let state = writer
        .transaction(db.scope, |r| r.get(op.resource_id))?
        .lifecycle;
    assert_eq!(lease.operation, op.id);
    assert_eq!(lease.generation, Generation::FIRST);
    assert_eq!(lease.fence, Fence::FIRST.next()?);
    assert_eq!(
        (state.metadata.generation, state.fence),
        (lease.generation, lease.fence)
    );
    accounting(&db, 1);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn lease_insert_failure_and_explicit_abort_undo_capacity_and_both_fences() -> Result<()> {
    let db = Fixture::new();
    let mut owner = db.owner();
    register_node(&mut owner, &node(ONE))?;
    let writer = db.pool(1);
    let scheduler = db.scheduler(1);
    let op = create(&writer, db.scope)?;
    let before = writer.transaction(db.scope, |r| r.get(op.resource_id))?;
    let unchanged = |owner: &mut Client| -> Result<()> {
        accounting(&db, 0);
        assert_eq!(
            writer.transaction(db.scope, |r| r.get(op.resource_id))?,
            before
        );
        let row = owner
            .query_one(
                "SELECT generation,fencing_token,
                    (SELECT count(*) FROM orion.sandbox_leases),
                    (SELECT count(*) FROM orion.sandboxes WHERE assignment_generation IS NOT NULL
                        OR assigned_region IS NOT NULL OR runtime_backend IS NOT NULL)
                 FROM orion.sandbox_operations",
                &[],
            )
            .unwrap();
        let values: [i64; 4] = std::array::from_fn(|i| row.get(i));
        assert_eq!(values, [1, 1, 0, 0]);
        Ok(())
    };
    let result = scheduler.transaction(db.scope, |r| {
        r.reserve(op.id, &needs())?;
        Err::<(), _>(Code::Cancelled)
    });
    assert_eq!(result, Err(Code::Cancelled));
    unchanged(&mut owner)?;
    owner
        .batch_execute("ALTER TABLE orion.sandbox_leases ADD CONSTRAINT reject_lease CHECK(false)")
        .unwrap();
    let result = scheduler.transaction(db.scope, |r| {
        assert_eq!(
            r.reserve(op.id, &needs()).err(),
            Some(Code::InvalidArgument)
        );
        Ok(())
    });
    assert_eq!(result, Err(Code::InvalidArgument));
    unchanged(&mut owner)?;
    owner
        .batch_execute("ALTER TABLE orion.sandbox_leases DROP CONSTRAINT reject_lease")
        .unwrap();
    assert_eq!(
        reserve(&scheduler, db.scope, op.id)?.fence,
        Fence::FIRST.next()?
    );
    accounting(&db, 1);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn a_released_lease_cannot_return_capacity_twice_or_steal_a_replacement_slot() -> Result<()> {
    let db = Fixture::new();
    let s = db.scope;
    let other = Scope {
        project: ProjectId::generate(),
        ..s
    };
    db.provision(other);
    register_node(&mut db.owner(), &node(ONE.checked_add(ONE).unwrap()))?;
    let writer = db.pool(1);
    let scheduler = db.scheduler(1);
    let first = reserve(&scheduler, s, create(&writer, s)?.id)?;
    reserve(&scheduler, s, create(&writer, s)?.id)?;
    let next = create(&writer, other)?.id;
    assert_eq!(
        reserve(&scheduler, other, next).err(),
        Some(Code::ResourceExhausted)
    );
    accounting(&db, 2);
    let release = || scheduler.transaction(s, |r| r.release(first));
    release()?;
    assert_eq!(release(), Err(Code::StaleFence));
    accounting(&db, 1);
    let replacement = reserve(&scheduler, other, next)?;
    assert_ne!(replacement.id, first.id);
    assert_eq!(release(), Err(Code::StaleFence));
    accounting(&db, 2);
    Ok(())
}
