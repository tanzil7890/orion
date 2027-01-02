//! Private-cluster tests exercise metadata, locking and effective grants.
//! Signed envelopes and the real HTTP binary are tested separately.
use crate::Fixture;
use orion_application::Principal;
use orion_domain::{ProjectId, RequestId, Scope};
use orion_errors::{Code, Result};
use orion_store::{
    LATEST, Pool,
    catalog::{Change, Digest, Metadata, Record, State},
    migrate,
};
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

struct Catalog {
    db: Fixture,
    app: Pool,
    pins: Pool,
    caller: Principal,
}

impl Catalog {
    fn new() -> Self {
        let db = Fixture::new();
        db.grant_catalog();
        let app = Pool::publisher(vec![db.publisher(), db.publisher()]).unwrap();
        let pins = Pool::retention(vec![db.retention(), db.retention()]).unwrap();
        let caller = Principal {
            scope: db.scope,
            identity: 1,
        };
        Self {
            db,
            app,
            pins,
            caller,
        }
    }
    fn verify(&self, bytes: &[u8]) -> Result<(Scope, Metadata)> {
        let [number] = bytes else {
            return Err(Code::Forbidden);
        };
        Ok((
            self.db.scope,
            Metadata {
                revision: Digest::of(bytes),
                sequence: u64::from(*number),
                image_id: Digest::of(b"guest"),
                snapshot: Digest::of(b"warm"),
                name: "flash-v2".into(),
            },
        ))
    }
    fn apply(&self, key: &str, change: Change) -> Result<Record> {
        self.app.transaction(self.db.scope, |r| {
            r.submit_catalog(self.caller, key, change, |b| self.verify(b))
        })
    }
    fn get(&self, id: Digest) -> Result<Record> {
        self.app
            .transaction(self.db.scope, |r| r.catalog_record(id))
    }
    fn prepared(&self, n: u8) -> Result<Record> {
        let key = format!("template-request-{n}");
        let id = self.apply(&key, Change::Build(vec![n]))?.metadata.revision;
        let draft = self.apply(&key, Change::Draft(id))?;
        self.apply(
            &key,
            Change::Transition(id, draft.resource_version, State::Testing),
        )
    }
    fn transition(&self, item: &Record, state: State) -> Result<Record> {
        self.apply(
            "transition-key-001",
            Change::Transition(item.metadata.revision, item.resource_version, state),
        )
    }
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn v7_upgrade_preserves_existing_work_without_granting_publication() -> Result<()> {
    let db = Fixture::at(7);
    let mut owner = db.owner();
    let (_, pending) = crate::upgrade::seed_v2(&mut owner, false);
    migrate(&mut owner, LATEST)?;
    migrate(&mut owner, LATEST)?;
    assert_eq!(
        db.pool(1)
            .transaction(db.scope, |r| r.operation(pending.id))?,
        pending
    );
    assert_eq!(
        Pool::publisher(vec![db.limited()]).err(),
        Some(Code::Forbidden)
    );
    assert_eq!(
        Pool::retention(vec![db.scheduling()]).err(),
        Some(Code::Forbidden)
    );
    db.grant_catalog();
    let publisher = Pool::publisher(vec![db.publisher()])?;
    assert!(publisher.transaction(db.scope, |r| r.catalog())?.is_empty());
    assert_eq!(
        db.scheduler(1)
            .transaction(db.scope, |r| r.operation(pending.id))?,
        pending
    );
    assert_eq!(migrate(&mut owner, 7), Err(Code::PreconditionFailed));
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn rollout_is_immutable_monotonic_and_preserves_prior_revisions() -> Result<()> {
    let c = Catalog::new();
    let older = c.prepared(1)?;
    let active = c.transition(&c.prepared(2)?, State::Published)?;
    let next = c.prepared(3)?;
    assert_eq!(active.metadata.image_id, next.metadata.image_id);
    assert_eq!(
        c.transition(&older, State::Published),
        Err(Code::StaleFence)
    );
    let published = c.transition(&next, State::Published)?;
    assert_eq!(published.state, State::Published);
    assert_eq!(c.transition(&next, State::Published)?, published);
    let previous = c.get(active.metadata.revision)?;
    assert_eq!(previous.state, State::Deprecated);
    assert_eq!(previous.metadata, active.metadata);
    assert_eq!(
        c.transition(&active, State::Revoked),
        Err(Code::PreconditionFailed)
    );
    let revoked = c.transition(&published, State::Revoked)?;
    assert_eq!(
        c.transition(&older, State::Published),
        Err(Code::StaleFence)
    );
    assert_eq!(c.transition(&revoked, State::Testing), Err(Code::Conflict));
    assert_eq!(
        c.apply("template-request-3", Change::Build(vec![4])),
        Err(Code::IdempotencyKeyReused)
    );
    assert_eq!(
        c.apply("template-request-3", Change::Build(vec![3]))?,
        revoked
    );
    assert_eq!(
        c.apply("another-request-03", Change::Build(vec![3])),
        Err(Code::Conflict)
    );
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn contention_and_retention_hold_their_original_revision() -> Result<()> {
    let c = Catalog::new();
    let active = c.transition(&c.prepared(1)?, State::Published)?;
    let id = active.metadata.revision;
    let key = RequestId::generate();
    let scope = c.db.scope;
    let pin = || {
        c.pins
            .transaction(scope, |r| r.pin_template(id, key, |bytes| c.verify(bytes)))
    };
    let collect = || c.pins.transaction(scope, |r| r.collect_templates());
    assert_eq!(
        c.pins
            .transaction(scope, |r| r.pin_template(id, key, |_| Err(Code::Forbidden))),
        Err(Code::Forbidden)
    );
    let (entered, ready) = mpsc::channel();
    let (go, release) = mpsc::channel();
    let mut observer = c.db.owner();
    thread::scope(|s| {
        let c = &c;
        let writer = s.spawn(move || {
            c.pins.transaction(scope, |r| {
                let bytes = r.pin_template(id, key, |b| c.verify(b))?;
                entered.send(()).unwrap();
                release.recv_timeout(Duration::from_secs(3)).unwrap();
                Ok(bytes)
            })
        });
        ready.recv_timeout(Duration::from_secs(3)).unwrap();
        let deny = s.spawn(|| c.transition(&active, State::Revoked));
        let gc = s.spawn(collect);
        // Confirm both competitors are actually waiting on the in-flight
        // pin. Starting two threads alone does not establish contention.
        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            let waiting: i64 = observer
                .query_one(
                    "SELECT count(*) FROM pg_locks WHERE locktype='advisory' AND NOT granted
                 AND database=(SELECT oid FROM pg_database WHERE datname=current_database())",
                    &[],
                )
                .unwrap()
                .get(0);
            if waiting == 2 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "expected two waiting transactions"
            );
            thread::sleep(Duration::from_millis(5));
        }
        go.send(()).unwrap();
        assert_eq!(writer.join().unwrap(), Ok(vec![1]));
        assert_eq!(deny.join().unwrap().unwrap().state, State::Revoked);
        assert_eq!(gc.join().unwrap(), Ok(0));
    });
    assert_eq!(pin(), Err(Code::Forbidden));
    assert_eq!(collect()?, 0);
    assert!(c.get(id)?.retained);
    let replacement = Pool::retention(vec![c.db.retention()])?;
    replacement.transaction(scope, |r| r.release_template(id, key))?;
    assert_eq!(collect()?, 1);
    assert_eq!(collect()?, 0);
    assert!(!c.get(id)?.retained);
    assert_eq!(pin(), Err(Code::Forbidden));
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn released_holders_cannot_be_reused_and_catalog_limits_preserve_retries() -> Result<()> {
    let c = Catalog::new();
    let active = c.transition(&c.prepared(1)?, State::Published)?;
    let id = active.metadata.revision;
    let holder = RequestId::generate();
    let pin = || {
        c.pins
            .transaction(c.db.scope, |r| r.pin_template(id, holder, |b| c.verify(b)))
    };
    assert_eq!(pin()?, pin()?);
    for _ in 0..2 {
        c.pins
            .transaction(c.db.scope, |r| r.release_template(id, holder))?;
    }
    assert_eq!(pin(), Err(Code::Conflict));
    for n in 2..=64 {
        c.apply(&format!("template-request-{n}"), Change::Build(vec![n]))?;
    }
    assert_eq!(
        c.apply("template-request-65", Change::Build(vec![65])),
        Err(Code::ResourceExhausted)
    );
    assert_eq!(
        c.apply("template-request-1", Change::Build(vec![1]))?,
        active
    );
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn project_isolation_verifier_and_least_privilege() -> Result<()> {
    let c = Catalog::new();
    let active = c.transition(&c.prepared(1)?, State::Published)?;
    let id = active.metadata.revision;
    let other = Scope {
        project: ProjectId::generate(),
        ..c.db.scope
    };
    c.db.provision(other);
    let other_principal = Principal {
        scope: other,
        ..c.caller
    };
    assert_eq!(
        c.app.transaction(other, |r| r.catalog_record(id)),
        Err(Code::NotFound)
    );
    assert_eq!(
        c.app.transaction(other, |r| r.submit_catalog(
            other_principal,
            "template-request-1",
            Change::Build(vec![1]),
            |b| c.verify(b)
        )),
        Err(Code::Forbidden)
    );
    assert_eq!(
        c.app.transaction(other, |r| r.submit_catalog(
            c.caller,
            "template-request-1",
            Change::Build(vec![1]),
            |b| c.verify(b)
        )),
        Err(Code::Forbidden)
    );
    assert!(c.app.transaction(other, |r| r.catalog())?.is_empty());
    assert_eq!(
        Pool::new(vec![c.db.publisher()]).err(),
        Some(Code::Forbidden)
    );
    assert_eq!(
        Pool::publisher(vec![c.db.limited()]).err(),
        Some(Code::Forbidden)
    );
    assert_eq!(
        Pool::publisher(vec![c.db.retention()]).err(),
        Some(Code::Forbidden)
    );
    assert!(
        c.db.publisher()
            .query("SELECT * FROM orion.template_revisions", &[])
            .unwrap()
            .is_empty()
    );
    assert!(
        c.db.publisher()
            .query("SELECT * FROM orion.template_pins", &[])
            .is_err()
    );
    assert!(
        c.db.retention()
            .query("SELECT * FROM orion.sandboxes", &[])
            .is_err()
    );
    for grant in [
        "UPDATE (revision) ON orion.template_revisions",
        "INSERT (published_once) ON orion.template_revisions",
        "UPDATE (envelope) ON orion.template_revisions",
        "UPDATE (released) ON orion.template_pins",
    ] {
        let mut owner = c.db.owner();
        owner
            .batch_execute(&format!("GRANT {grant} TO {}_publisher", c.db.name))
            .unwrap();
        assert_eq!(
            Pool::publisher(vec![c.db.publisher()]).err(),
            Some(Code::Forbidden),
            "{grant}"
        );
        owner
            .batch_execute(&format!("REVOKE {grant} FROM {}_publisher", c.db.name))
            .unwrap();
        Pool::publisher(vec![c.db.publisher()])?;
    }
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn competing_builds_converge_and_failure_cannot_deprecate_the_current_revision() -> Result<()> {
    let c = Catalog::new();
    let request = || c.apply("template-request-1", Change::Build(vec![1]));
    let (left, right) = thread::scope(|s| {
        let one = s.spawn(request);
        (request(), one.join().unwrap())
    });
    assert_eq!(left?, right?);
    let active = c.transition(&c.prepared(1)?, State::Published)?;
    let next = c.prepared(2)?;
    c.db.owner()
        .batch_execute(
            "ALTER TABLE orion.template_revisions
        ADD CHECK(sequence<>2 OR state<>'published')",
        )
        .unwrap();
    assert_eq!(
        c.transition(&next, State::Published),
        Err(Code::InvalidArgument)
    );
    assert_eq!(c.get(active.metadata.revision)?, active);
    assert_eq!(c.get(next.metadata.revision)?, next);
    Ok(())
}
