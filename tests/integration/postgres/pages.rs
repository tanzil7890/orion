use super::{Fixture, lifecycle, upgrade};
use orion_application::{Page, Principal};
use orion_domain::*;
use orion_errors::{Code, Result};
use orion_store::{LATEST, Pool, migrate};

fn actor(scope: Scope) -> Principal {
    Principal {
        scope,
        identity: u64::MAX,
    }
}

fn list(pool: &Pool, p: Principal, size: usize, token: Option<&str>) -> Result<Page> {
    pool.transaction(p.scope, |r| r.list(p, size, token))
}

fn ids(page: &Page) -> Vec<SandboxId> {
    page.items.iter().map(|s| s.lifecycle.metadata.id).collect()
}

#[cfg(feature = "dev-model")]
#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn model_membership_and_cursor_scope_are_checked_before_paging() -> Result<()> {
    let db = Fixture::new();
    let p = actor(db.scope);
    let pool = db.pool(1);
    let digest = orion_store::model::digest();
    let spec = SandboxSpec::new(
        RuntimeProfile::Auto,
        "dev.v1".into(),
        Limits::new(100, 64)?,
        vec![Capability::Script],
        Labels::new(),
    )?;
    let (a, b) = pool.transaction(p.scope, |r| {
        r.create(&lifecycle::spec(), digest, 1)?;
        let a = r.create(&spec, digest, 2)?;
        r.create(&spec, [9; 32], 3)?;
        let b = r.create(&spec, digest, 4)?;
        Ok((a.resource_id, b.resource_id))
    })?;
    let model =
        |token: Option<&str>| pool.transaction(p.scope, |r| r.list_model(p, 1, token, digest));
    assert_eq!(
        pool.transaction(p.scope, |r| r.list_model(p, 1, None, [9; 32]))
            .err(),
        Some(Code::Forbidden)
    );
    let first = model(None)?;
    assert_eq!(ids(&first), [a]);
    let token = first.next_page_token.as_deref().unwrap();
    let second = model(Some(token))?;
    assert_eq!(ids(&second), [b]);
    assert!(second.next_page_token.is_none());
    assert_eq!(
        list(&pool, p, 1, Some(token)).err(),
        Some(Code::InvalidArgument)
    );
    let all = list(&pool, p, 1, None)?;
    assert_eq!(
        model(all.next_page_token.as_deref()).err(),
        Some(Code::InvalidArgument)
    );
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn an_earlier_uncommitted_insert_cannot_appear_on_a_later_page() -> Result<()> {
    let db = Fixture::new();
    let p = actor(db.scope);
    let pool = db.pool(2);
    let create = || pool.transaction(p.scope, |r| r.create(&lifecycle::spec(), [1; 32], 5));
    let a = create()?;
    let (late, b, token) = pool.transaction(p.scope, |writer| {
        let late = writer.create(&lifecycle::spec(), [1; 32], 4)?;
        // Another connection inserts after the pending row but commits first.
        let b = create()?;
        let first = list(&pool, p, 1, None)?;
        assert_eq!(ids(&first), [a.resource_id]);
        Ok((late, b, first.next_page_token.unwrap()))
    })?;
    let c = create()?;
    drop(pool);

    let reopened = db.pool(1);
    reopened.transaction(p.scope, |r| {
        r.request(b.resource_id, Kind::Delete, ResourceVersion::FIRST, 6)
    })?;
    for _ in 0..2 {
        let rest = list(&reopened, p, 1, Some(&token))?;
        assert_eq!(ids(&rest), [b.resource_id]);
        assert_eq!(rest.items[0].lifecycle.desired_state, Desired::Deleted);
        assert!(rest.next_page_token.is_none());
    }
    assert_eq!(
        ids(&list(&reopened, p, 100, None)?),
        [
            a.resource_id,
            late.resource_id,
            b.resource_id,
            c.resource_id
        ]
    );
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn tokens_bind_the_principal_scope_shape_and_original_expiry() -> Result<()> {
    let db = Fixture::new();
    let p = actor(db.scope);
    let pool = db.pool(1);
    let token = pool.transaction(p.scope, |r| {
        assert!(r.list(p, 1, None)?.items.is_empty());
        for _ in 0..3 {
            r.create(&lifecycle::spec(), [1; 32], 5)?;
        }
        // Even inserts from the same transaction after the list stay out.
        let first = r.list(p, 1, None)?;
        r.create(&lifecycle::spec(), [1; 32], 5)?;
        Ok(first.next_page_token.unwrap())
    })?;
    for scope in [
        Scope {
            project: ProjectId::generate(),
            ..p.scope
        },
        Scope {
            org: OrganizationId::generate(),
            project: ProjectId::generate(),
        },
    ] {
        db.provision(scope);
        assert!(list(&pool, actor(scope), 1, None)?.items.is_empty());
        assert_eq!(
            list(&pool, actor(scope), 1, Some(&token)).err(),
            Some(Code::InvalidArgument)
        );
        assert_eq!(
            pool.transaction(scope, |r| r.list(p, 1, Some(&token)))
                .err(),
            Some(Code::Forbidden)
        );
    }
    let sibling = Principal { identity: 7, ..p };
    assert_eq!(
        list(&pool, sibling, 1, Some(&token)).err(),
        Some(Code::InvalidArgument)
    );
    for size in [0, 2, 101, usize::MAX] {
        assert_eq!(
            list(&pool, p, size, Some(&token)).err(),
            Some(Code::InvalidArgument)
        );
    }
    for value in ["bad", &token.replace('-', "")] {
        assert_eq!(
            list(&pool, p, 1, Some(value)).err(),
            Some(Code::InvalidArgument)
        );
    }
    let next = list(&pool, p, 1, Some(&token))?.next_page_token.unwrap();
    assert_ne!(token, next);
    let last = list(&pool, p, 1, Some(&next))?;
    assert_eq!(last.items.len(), 1);
    assert!(last.next_page_token.is_none());

    assert!(
        db.limited()
            .query("SELECT * FROM orion.sandbox_pages", &[])
            .unwrap()
            .is_empty()
    );
    let mut owner = db.owner();
    let bounds: bool = owner
        .query_one(
            "SELECT count(*)=2 AND count(DISTINCT expires_at)=1 AND
            max(expires_at) BETWEEN clock_timestamp() AND clock_timestamp()+interval '5 minutes'
         FROM orion.sandbox_pages",
            &[],
        )
        .unwrap()
        .get(0);
    assert!(bounds);
    owner
        .batch_execute("UPDATE orion.sandbox_pages SET expires_at='epoch'")
        .unwrap();
    for expired in [&token, &next] {
        assert_eq!(
            list(&pool, p, 1, Some(expired)).err(),
            Some(Code::InvalidArgument)
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn exhausted_slots_recycle_only_after_expiry() -> Result<()> {
    let db = Fixture::new();
    let p = actor(db.scope);
    let pool = db.pool(2);
    for _ in 0..2 {
        pool.transaction(p.scope, |r| r.create(&lifecycle::spec(), [1; 32], 1))?;
    }
    let mut owner = db.owner();
    owner.batch_execute(
        "INSERT INTO orion.sandbox_pages
            (tenant_id,project_id,slot,actor,page_size,last_position,end_position,initial_snapshot,expires_at)
         SELECT tenant_id,id,slot,int8send(1),1,1,2,pg_current_snapshot(),clock_timestamp()+interval '5 minutes'
         FROM orion.projects CROSS JOIN generate_series(1,1024) AS slots(slot)"
    ).unwrap();
    assert_eq!(list(&pool, p, 1, None).err(), Some(Code::ResourceExhausted));
    assert_eq!(list(&pool, p, 2, None)?.items.len(), 2);
    let old: uuid::Uuid = owner
        .query_one(
            "UPDATE orion.sandbox_pages SET expires_at='epoch' WHERE slot=1 RETURNING token",
            &[],
        )
        .unwrap()
        .get(0);
    // Two workers race for the only expired slot. Only one can own it.
    let barrier = std::sync::Barrier::new(2);
    let claim = || {
        barrier.wait();
        list(&pool, p, 1, None)
    };
    let (left, right) = std::thread::scope(|s| {
        let peer = s.spawn(claim);
        let here = claim();
        (peer.join().unwrap(), here)
    });
    let winner = match (left, right) {
        (Ok(page), Err(Code::ResourceExhausted)) | (Err(Code::ResourceExhausted), Ok(page)) => page,
        result => panic!("expected one winner, got {result:?}"),
    };
    let next = winner.next_page_token.unwrap();
    assert_ne!(old.to_string(), next);
    assert_eq!(list(&pool, p, 1, Some(&next))?.items.len(), 1);
    assert_eq!(list(&pool, p, 1, None).err(), Some(Code::ResourceExhausted));
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn v5_upgrade_preserves_rows_and_keeps_insert_order_fields_private() -> Result<()> {
    let db = Fixture::at(5);
    let mut owner = db.owner();
    let (_, prior) = upgrade::seed_v2(&mut owner, true);
    migrate(&mut owner, LATEST)?;
    assert_eq!(Pool::new(vec![db.limited()]).err(), Some(Code::Forbidden));
    db.grant_pages();
    let (_, after) = upgrade::seed_v2(&mut owner, false);
    let p = actor(db.scope);
    let pool = db.pool(1);
    let first = list(&pool, p, 1, None)?;
    assert_eq!(ids(&first), [prior.resource_id]);
    assert_eq!(
        ids(&list(&pool, p, 1, first.next_page_token.as_deref())?),
        [after.resource_id]
    );
    for grant in [
        "INSERT (list_position) ON orion.sandboxes",
        "INSERT (inserted_xid) ON orion.sandboxes",
        "UPDATE (inserted_xid) ON orion.sandboxes",
        "INSERT (token) ON orion.sandbox_pages",
        "UPDATE (project_id) ON orion.sandbox_pages",
        "DELETE ON orion.sandbox_pages",
    ] {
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
        assert!(Pool::new(vec![db.limited()]).is_ok());
    }
    Ok(())
}
