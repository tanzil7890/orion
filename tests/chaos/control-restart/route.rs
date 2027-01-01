//! Authorization is established at issue time. Verification uses only the
//! signed envelopes, locally pinned key and the verifier's current time.
use super::*;
use orion_control::wiring::route::Authority;
use orion_crypto::route_token::{MAX_TTL_MS, Signer as RouteSigner, Verifier};
use std::time::{SystemTime, UNIX_EPOCH};

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn route_requires_an_enrolled_ready_writer_and_the_exact_authorized_scope() -> Result<()> {
    let lab = Lab::new()?;
    let scope = lab.db.scope;
    let scheduler = lab.db.scheduler(1);
    let signer = RouteSigner::from_pkcs8(12, &signer())?;
    let authority = Authority {
        scheduler: &scheduler,
        signer: &signer,
    };
    let mut node = Local(lab.agent(Slot::default())?);
    let lease = lab.reserve()?;
    let grant = |scope, lease| authority.issue(scope, lease, "uid-60977", [1; 32]);
    assert_eq!(grant(scope, lease).err(), Some(Code::StaleFence));
    assert_eq!(lab.step(&mut node)?, Outcome::Ready);
    let issued = grant(scope, lease)?;
    let reader = Verifier::new(12, signer.public())?;
    let claims = reader.verify(&issued.token, now())?;
    let update = reader.update(&issued.update, now())?;
    assert_eq!(claims.binding, update.binding);
    assert_eq!(claims.expires_ms, update.expires_ms);
    assert_eq!(issued.expires_ms, update.expires_ms);
    assert!(!update.revoked && update.expires_ms - update.issued_ms <= MAX_TTL_MS);
    let binding = issued.binding;
    assert_eq!(binding, claims.binding);
    assert_eq!(binding.lease, lease);
    assert_eq!(binding.scope, scope);
    assert_eq!(binding.region, lab.node.region);
    assert_eq!(binding.policy, [1; 32]);
    assert_eq!(binding.revision, stop::version(&lab)?.get());
    let sibling = Scope {
        project: ProjectId::generate(),
        ..scope
    };
    lab.db.provision(sibling);
    for other in [
        sibling,
        Scope {
            org: OrganizationId::generate(),
            ..scope
        },
    ] {
        assert_eq!(grant(other, lease).err(), Some(Code::NotFound));
    }
    for stale in [
        Lease {
            id: uuid::Uuid::new_v4(),
            ..lease
        },
        Lease {
            node: NodeId::generate(),
            ..lease
        },
        Lease {
            generation: lease.generation.next()?,
            ..lease
        },
        Lease {
            fence: lease.fence.next()?,
            ..lease
        },
    ] {
        assert_eq!(grant(scope, stale).err(), Some(Code::StaleFence));
    }
    assert_eq!(
        lab.db.pool(1).transaction(scope, |r| r.route_window(lease)),
        Err(Code::Forbidden)
    );
    Reconciler {
        scheduler: &scheduler,
        control: &lab.control,
    }
    .request_stop(scope, lease, stop::version(&lab)?)?;
    assert_eq!(grant(scope, lease).err(), Some(Code::StaleFence));
    let revoke = reader.update(&authority.revoke(&binding)?, now())?;
    assert_eq!(revoke.binding, binding);
    assert!(revoke.revoked);
    assert_eq!(revoke.expires_ms - revoke.issued_ms, MAX_TTL_MS);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn pending_renewals_and_ambiguous_results_cannot_issue_new_routes() -> Result<()> {
    let lab = Lab::new()?;
    let scope = lab.db.scope;
    let scheduler = lab.db.scheduler(1);
    let mut node = Local(lab.agent(Slot::default())?);
    assert_eq!(lab.step(&mut node)?, Outcome::Ready);
    let lease = lab.lease()?;
    let grant = || scheduler.transaction(scope, |r| r.route_window(lease));
    let before = grant()?;
    let command = prepare(&lab, &mut node.0, lease)?;
    assert_eq!(command.action, Action::Renew);
    assert_eq!(grant(), Err(Code::StaleFence));
    scheduler.transaction(scope, |r| r.uncertain_activation(&command))?;
    assert_eq!(grant(), Err(Code::StaleFence));
    // A successful inspection proves the prior guest is still present,
    // not that a particular renewal deadline reached the worker.
    assert_eq!(lab.step(&mut node)?, Outcome::Ready);
    assert_eq!(grant(), Err(Code::StaleFence));
    assert_eq!(lab.step(&mut node)?, Outcome::Ready);
    assert_eq!(grant()?.revision, before.revision);
    nodes::cordon(&mut lab.db.owner(), lab.node.id, true)?;
    assert_eq!(grant(), Err(Code::Unavailable));
    nodes::cordon(&mut lab.db.owner(), lab.node.id, false)?;
    assert_eq!(grant(), Err(Code::Unavailable));
    lab.refresh(&mut node.0, true)?;
    grant()?;
    lab.refresh(&mut node.0, false)?;
    assert_eq!(grant(), Err(Code::Unavailable));
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn issue_window_excludes_transit_and_worker_stop_margins() -> Result<()> {
    let lab = Lab::new()?;
    let scope = lab.db.scope;
    let pool = lab.db.scheduler(1);
    let signer = RouteSigner::from_pkcs8(1, &signer())?;
    let authority = Authority {
        scheduler: &pool,
        signer: &signer,
    };
    let mut node = Local(lab.agent(Slot::default())?);
    assert_eq!(lab.step(&mut node)?, Outcome::Ready);
    let lease = lab.lease()?;
    let issue = || authority.issue(scope, lease, "client", [2; 32]);
    let shorten = |seconds: i32| {
        lab.db.owner().batch_execute(&format!(
        "UPDATE orion.sandbox_leases SET expires_at=clock_timestamp()+interval '{seconds} seconds'"
    )).unwrap()
    };
    shorten(6);
    let grant = issue()?;
    let claims = Verifier::new(1, signer.public())?.verify(&grant.token, now())?;
    assert!(claims.expires_ms - claims.issued_ms <= 3000);
    shorten(3);
    assert_eq!(issue().err(), Some(Code::StaleFence));
    Ok(())
}
