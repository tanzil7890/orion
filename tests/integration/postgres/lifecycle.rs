use crate::Fixture;
use orion_domain::*;
use orion_errors::{Code, Result};
use orion_state_machine::{Event, Lifecycle};
use orion_store::Repository;
use std::{sync::mpsc, thread, time::Duration};

const DIGEST: [u8; 32] = [0xa5; 32];

#[track_caller]
fn hidden<T>(result: Result<T>) {
    assert_eq!(result.err(), Some(Code::NotFound));
}

pub(super) fn spec() -> SandboxSpec {
    SandboxSpec::new(
        RuntimeProfile::Flash,
        "flash.v2".into(),
        Limits::new(500, 128).unwrap(),
        vec![Capability::Script, Capability::DurableCheckpoint],
        Labels::from([("stage".into(), "integration".into())]),
    )
    .unwrap()
}

fn create(repo: &mut Repository<'_>) -> Result<Operation> {
    repo.create(&spec(), DIGEST, 10)
}

fn ready(repo: &mut Repository<'_>) -> Result<Operation> {
    let op = create(repo)?;
    assert_eq!(op.kind, Kind::Create);
    assert_eq!(op.state, State::Pending);
    assert_eq!(
        repo.advance(op.id, Event::Dispatch, 11)?.state,
        State::Running
    );
    for phase in [Phase::Placing, Phase::Starting, Phase::Ready] {
        repo.observe(op.resource_id, Generation::FIRST, Fence::FIRST, phase, 12)?;
    }
    repo.advance(op.id, Event::Success, 13)
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn completed_create_survives_reopening_the_pool() -> Result<()> {
    let db = Fixture::new();
    let s = db.scope;
    let op = db.pool(1).transaction(s, ready)?;
    assert_eq!(op.state, State::Succeeded);
    assert_eq!((op.created_at, op.updated_at), (10, 13));

    let pool = db.pool(1);
    let sb = pool.transaction(s, |r| r.get(op.resource_id))?;
    assert_eq!(sb.spec, spec());
    assert_eq!(sb.template_digest, DIGEST);
    let mut expected = Lifecycle::new(op.resource_id, 10);
    for phase in [Phase::Placing, Phase::Starting, Phase::Ready] {
        expected = expected.observe(Generation::FIRST, Fence::FIRST, phase, 12)?;
    }
    assert_eq!(sb.lifecycle, expected);
    assert_eq!(pool.transaction(s, |r| r.operation(op.id))?, op);
    assert_eq!(
        pool.transaction(s, |r| r.advance(op.id, Event::Cancel, 14)),
        Err(Code::Conflict)
    );
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn uncertain_effect_is_pollable_and_cannot_be_dispatched_again() -> Result<()> {
    let db = Fixture::new();
    let s = db.scope;
    let op = db.pool(1).transaction(s, |r| {
        let id = create(r)?.id;
        r.advance(id, Event::Dispatch, 11)?;
        r.advance(id, Event::Uncertain, 12)
    })?;
    assert_eq!(
        (op.state, op.error),
        (State::Running, Some(Code::OutcomeUnknown))
    );
    let pool = db.pool(1);
    assert_eq!(
        pool.transaction(s, |r| r.advance(op.id, Event::Dispatch, 13)),
        Err(Code::Conflict)
    );
    assert_eq!(pool.transaction(s, |r| r.operation(op.id))?, op);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn stale_intent_generation_and_fence_leave_current_state_intact() -> Result<()> {
    let db = Fixture::new();
    let s = db.scope;
    let pool = db.pool(1);
    let id = pool.transaction(s, ready)?.resource_id;
    let current = pool.transaction(s, |r| r.get(id))?.lifecycle;
    let version = current.metadata.resource_version;
    pool.transaction(s, |r| r.request(id, Kind::Hibernate, version, 14))?;
    let expected = current.request(Kind::Hibernate, version, 14)?;
    assert_eq!(
        pool.transaction(s, |r| r.request(id, Kind::Delete, version, 15)),
        Err(Code::PreconditionFailed)
    );
    for (generation, fence) in [
        (current.metadata.generation, expected.fence),
        (expected.metadata.generation, expected.fence.next()?),
    ] {
        let update = pool.transaction(s, |r| {
            r.observe(id, generation, fence, Phase::Hibernating, 15)
        });
        assert_eq!(update, Err(Code::StaleFence));
    }
    assert_eq!(pool.transaction(s, |r| r.get(id))?.lifecycle, expected);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn reused_connection_never_crosses_organization_or_project() -> Result<()> {
    let db = Fixture::new();
    let s = db.scope;
    let pool = db.pool(1);
    let op = pool.transaction(s, create)?;
    let id = op.resource_id;
    let sibling = Scope {
        project: ProjectId::generate(),
        ..s
    };
    let foreign = Scope {
        org: OrganizationId::generate(),
        project: ProjectId::generate(),
    };
    for other in [sibling, foreign] {
        db.provision(other);
        let own = pool.transaction(other, create)?;
        assert_eq!(pool.transaction(other, |r| r.operation(own.id))?, own);
        hidden(pool.transaction(s, |r| r.get(own.resource_id)));
    }
    let wrong_org = Scope {
        org: foreign.org,
        ..s
    };
    hidden(pool.transaction(wrong_org, create));
    for other in [sibling, foreign, wrong_org] {
        hidden(pool.transaction(other, |r| r.get(id)));
        hidden(pool.transaction(other, |r| r.operation(op.id)));
        hidden(pool.transaction(other, |r| {
            r.request(id, Kind::Delete, ResourceVersion::FIRST, 11)
        }));
        hidden(pool.transaction(other, |r| {
            r.observe(id, Generation::FIRST, Fence::FIRST, Phase::Placing, 11)
        }));
        hidden(pool.transaction(other, |r| r.advance(op.id, Event::Dispatch, 11)));
    }
    assert_eq!(pool.transaction(s, |r| r.operation(op.id))?, op);
    assert_eq!(
        pool.transaction(s, |r| r.get(id))?.lifecycle,
        Lifecycle::new(id, 10)
    );
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn explicit_error_rolls_back_both_resource_and_operation() {
    let db = Fixture::new();
    let s = db.scope;
    let pool = db.pool(1);
    let mut created = None;
    let result = pool.transaction(s, |r| {
        created = Some(ready(r)?);
        Err::<(), _>(Code::Cancelled)
    });
    assert_eq!(result, Err(Code::Cancelled));
    let op = created.unwrap();
    hidden(pool.transaction(s, |r| r.get(op.resource_id)));
    hidden(pool.transaction(s, |r| r.operation(op.id)));
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn concurrent_intents_with_one_version_have_exactly_one_winner() -> Result<()> {
    let db = Fixture::new();
    let s = db.scope;
    let pool = db.pool(2);
    let id = pool.transaction(s, ready)?.resource_id;
    let initial = pool.transaction(s, |r| r.get(id))?.lifecycle;
    let version = initial.metadata.resource_version;

    // Rendezvous after both transactions have checked out a connection, before either writes.
    let race = |kind, tx: mpsc::Sender<()>, rx: mpsc::Receiver<()>| {
        pool.transaction(s, |r| {
            tx.send(()).unwrap();
            rx.recv_timeout(Duration::from_secs(5)).unwrap();
            r.request(id, kind, version, 14)
        })
    };
    let (a, b) = thread::scope(|threads| {
        let (left, first) = mpsc::channel();
        let (right, second) = mpsc::channel();
        let writer = threads.spawn(|| race(Kind::Hibernate, left, second));
        let other = race(Kind::Delete, right, first);
        (writer.join().unwrap(), other)
    });
    let winner = match (a, b) {
        (Ok(op), Err(Code::PreconditionFailed)) | (Err(Code::PreconditionFailed), Ok(op)) => op,
        other => panic!("expected one successful intent and one stale version, got {other:?}"),
    };
    assert_eq!(pool.transaction(s, |r| r.operation(winner.id))?, winner);
    assert_eq!(
        pool.transaction(s, |r| r.get(id))?.lifecycle,
        initial.request(winner.kind, version, 14)?
    );
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn superseding_delete_cancels_pending_but_never_replays_an_uncertain_effect() -> Result<()> {
    let db = Fixture::new();
    let pool = db.pool(1);
    let s = db.scope;
    let op = pool.transaction(s, create)?;
    let delete = pool.transaction(s, |r| {
        r.request(op.resource_id, Kind::Delete, ResourceVersion::FIRST, 20)
    })?;
    assert_eq!(
        pool.transaction(s, |r| r.operation(op.id))?.state,
        State::Cancelled
    );
    assert_eq!(
        pool.transaction(s, |r| r.advance(op.id, Event::Dispatch, 21)),
        Err(Code::StaleFence)
    );
    pool.transaction(s, |r| {
        r.advance(delete.id, Event::Dispatch, 22)?;
        for phase in [Phase::Deleting, Phase::Deleted] {
            r.observe(
                op.resource_id,
                Generation::FIRST.next()?,
                Fence::FIRST,
                phase,
                23,
            )?;
        }
        r.advance(delete.id, Event::Success, 24)
    })?;
    assert_eq!(
        pool.transaction(s, |r| r.get(op.resource_id))?
            .lifecycle
            .metadata
            .deleted_at,
        Some(23)
    );
    let op = pool.transaction(s, create)?;
    for event in [Event::Dispatch, Event::Uncertain] {
        pool.transaction(s, |r| r.advance(op.id, event, 25))?;
        assert_eq!(
            pool.transaction(s, |r| r.request(
                op.resource_id,
                Kind::Delete,
                ResourceVersion::FIRST,
                26
            )),
            Err(Code::Conflict)
        );
    }
    assert_eq!(
        pool.transaction(s, |r| r.advance(op.id, Event::Success, 27)),
        Err(Code::Conflict)
    );
    assert_eq!(
        pool.transaction(s, |r| r.operation(op.id))?.error,
        Some(Code::OutcomeUnknown)
    );
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn hibernate_resume_and_terminal_error_use_the_same_fenced_transitions() -> Result<()> {
    let db = Fixture::new();
    let s = db.scope;
    let pool = db.pool(1);
    let id = pool.transaction(s, ready)?.resource_id;
    for (kind, before, after) in [
        (Kind::Hibernate, Phase::Hibernating, Phase::Hibernated),
        (Kind::Resume, Phase::Resuming, Phase::Ready),
    ] {
        let old = pool.transaction(s, |r| r.get(id))?.lifecycle;
        let generation = old.metadata.generation.next()?;
        let op = pool.transaction(s, |r| {
            r.request(id, kind, old.metadata.resource_version, 20)
        })?;
        let complete = pool.transaction(s, |r| {
            r.advance(op.id, Event::Dispatch, 21)?;
            r.observe(id, generation, old.fence, before, 22)?;
            let done = r.observe(id, generation, old.fence, after, 23)?;
            assert_eq!(r.observe(id, generation, old.fence, after, 24)?, done);
            r.advance(op.id, Event::Success, 25)
        })?;
        assert_eq!(pool.transaction(s, |r| r.operation(op.id))?, complete);
        assert_eq!(complete.state, State::Succeeded);
    }
    let failed = pool.transaction(s, |r| {
        let op = create(r)?;
        r.advance(op.id, Event::Dispatch, 11)?;
        r.observe(
            op.resource_id,
            Generation::FIRST,
            Fence::FIRST,
            Phase::Failed,
            12,
        )?;
        r.advance(op.id, Event::Failure(Code::ResourceExhausted), 13)
    })?;
    assert_eq!(failed.state, State::Failed);
    assert_eq!(failed.error, Some(Code::ResourceExhausted));
    assert_eq!(
        db.pool(1).transaction(s, |r| r.operation(failed.id))?,
        failed
    );
    Ok(())
}
