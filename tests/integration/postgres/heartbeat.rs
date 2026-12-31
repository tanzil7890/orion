//! Registration, recovery and authority checks on independent sessions.
use super::placement::{needs, node, script, spec};
use super::reservation::{ONE, accounting};
use super::*;
use orion_errors::Result;
use orion_placement::Node;
use orion_protocol::activation::{Report, Signer};
use orion_store::{nodes::*, register_node};

fn signed(signer: &Signer, entry: &Node, challenge: RequestId) -> Result<Vec<u8>> {
    signer.sign(&Report {
        node: entry.clone(),
        challenge,
    })
}

fn send(owner: &mut Client, entry: &Node, signer: &Signer, nonce: RequestId) -> Result<()> {
    heartbeat(owner, signer.public(), &signed(signer, entry, nonce)?)
}

fn refresh(signer: &Signer, owner: &mut Client, entry: &Node) -> Result<()> {
    let nonce = challenge(owner, entry.id)?;
    send(owner, entry, signer, nonce)
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn enrollment_requires_unique_identity_and_a_first_verified_report() -> Result<()> {
    let db = Fixture::new();
    let signer = Signer::generate()?;
    let mut owner = db.owner();
    let entry = node(ONE);
    assert_eq!(
        enroll(&mut owner, &entry, [0; 32]),
        Err(Code::InvalidArgument)
    );
    enroll(&mut owner, &entry, signer.public())?;
    assert_eq!(enroll(&mut owner, &entry, [9; 32]), Err(Code::Conflict));
    assert_eq!(
        enroll(&mut owner, &node(ONE), signer.public()),
        Err(Code::Conflict)
    );
    assert_eq!(register_node(&mut owner, &entry), Err(Code::Conflict));
    assert_eq!(health(&mut owner, entry.id)?, Health::Enrolled);

    let scheduler = db.scheduler(1);
    let op = scheduler.transaction(db.scope, |r| r.create(&script(), [3; 32], 1))?;
    let reserve = || scheduler.transaction(db.scope, |r| r.reserve_enrolled(op.id, &needs()));
    assert_eq!(reserve(), Err(Code::Unavailable));
    refresh(&signer, &mut owner, &entry)?;
    assert_eq!(health(&mut owner, entry.id)?, Health::Healthy);
    let lease = reserve()?.lease;
    assert_eq!(lease.node, entry.id);
    accounting(&db, 1);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn challenge_is_bound_to_signer_inventory_and_database_time() -> Result<()> {
    let db = Fixture::new();
    let signer = Signer::generate()?;
    let mut owner = db.owner();
    let mut entry = node(ONE);
    enroll(&mut owner, &entry, signer.public())?;
    let old = challenge(&mut owner, entry.id)?;
    let nonce = challenge(&mut owner, entry.id)?;
    assert_ne!(old, nonce);
    assert_eq!(
        send(&mut owner, &entry, &signer, old),
        Err(Code::StaleFence)
    );
    assert_eq!(
        send(&mut owner, &entry, &Signer::generate()?, nonce),
        Err(Code::Unauthenticated)
    );
    let mut altered = signed(&signer, &entry, nonce)?;
    altered[0] ^= 1;
    assert_eq!(
        heartbeat(&mut owner, signer.public(), &altered),
        Err(Code::Unauthenticated)
    );
    assert_eq!(
        heartbeat(&mut owner, signer.public(), &[]),
        Err(Code::Unauthenticated)
    );
    let mut wrong = entry.clone();
    wrong.capacity.slots += 1;
    assert_eq!(
        send(&mut owner, &wrong, &signer, nonce),
        Err(Code::StaleFence)
    );
    wrong = entry.clone();
    wrong.template_digest[0] += 1;
    assert_eq!(
        send(&mut owner, &wrong, &signer, nonce),
        Err(Code::StaleFence)
    );
    wrong = entry.clone();
    wrong.hints.cache_pressure_pct = 101;
    assert_eq!(
        send(&mut owner, &wrong, &signer, nonce),
        Err(Code::InvalidArgument)
    );
    assert_eq!(health(&mut owner, entry.id)?, Health::Enrolled);
    owner
        .batch_execute("UPDATE orion.placement_nodes SET heartbeat_until='epoch'")
        .unwrap();
    assert_eq!(
        send(&mut owner, &entry, &signer, nonce),
        Err(Code::StaleFence)
    );

    entry.hints.warm_template = true;
    let live = challenge(&mut owner, entry.id)?;
    // A fresh session must recover the challenge, with no process-local cache.
    send(&mut db.owner(), &entry, &signer, live)?;
    assert_eq!(
        send(&mut owner, &entry, &signer, live),
        Err(Code::StaleFence)
    );
    let bounded: bool = owner
        .query_one(
            "SELECT heartbeat_challenge IS NULL AND heartbeat_until IS NULL AND
           valid_until BETWEEN last_heartbeat AND last_heartbeat + interval '15 seconds'
           AND (descriptor->'hints'->>'warm_template')::boolean FROM orion.placement_nodes",
            &[],
        )
        .unwrap()
        .get(0);
    assert!(bounded);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn concurrent_duplicate_reports_consume_one_challenge_once() -> Result<()> {
    let db = Fixture::new();
    let signer = Signer::generate()?;
    let mut left = db.owner();
    let mut right = db.owner();
    let entry = node(ONE);
    enroll(&mut left, &entry, signer.public())?;
    let nonce = challenge(&mut left, entry.id)?;
    let results = std::thread::scope(|s| {
        let first = s.spawn(|| send(&mut left, &entry, &signer, nonce));
        let second = send(&mut right, &entry, &signer, nonce);
        [first.join().unwrap(), second]
    });
    assert!(results.contains(&Ok(())) && results.contains(&Err(Code::StaleFence)));
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn operator_and_node_drains_and_failed_self_tests_block_placement() -> Result<()> {
    let db = Fixture::new();
    let signer = Signer::generate()?;
    let mut owner = db.owner();
    let mut entry = node(ONE);
    enroll(&mut owner, &entry, signer.public())?;
    let scheduler = db.scheduler(1);
    let op = scheduler.transaction(db.scope, |r| r.create(&script(), [3; 32], 1))?;
    let reserve = || scheduler.transaction(db.scope, |r| r.reserve_enrolled(op.id, &needs()));
    refresh(&signer, &mut owner, &entry)?;
    cordon(&mut owner, entry.id, true)?;
    refresh(&signer, &mut owner, &entry)?;
    assert_eq!(health(&mut owner, entry.id)?, Health::Draining);
    assert_eq!(reserve(), Err(Code::Unavailable));
    cordon(&mut owner, entry.id, false)?;
    assert_eq!(reserve(), Err(Code::Unavailable));
    entry.draining = true;
    refresh(&signer, &mut owner, &entry)?;
    assert_eq!(reserve(), Err(Code::Unavailable));
    entry.draining = false;
    entry.healthy = false;
    refresh(&signer, &mut owner, &entry)?;
    assert_eq!(health(&mut owner, entry.id)?, Health::Unhealthy);
    assert_eq!(reserve(), Err(Code::Unavailable));
    entry.healthy = true;
    refresh(&signer, &mut owner, &entry)?;
    assert_eq!(reserve()?.lease.node, entry.id);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn suspected_nodes_can_recover_but_confirmed_loss_is_terminal() -> Result<()> {
    let db = Fixture::new();
    let signer = Signer::generate()?;
    let mut owner = db.owner();
    let entry = node(ONE);
    enroll(&mut owner, &entry, signer.public())?;
    refresh(&signer, &mut owner, &entry)?;
    assert_eq!(
        confirm_loss(&mut owner, entry.id),
        Err(Code::PreconditionFailed)
    );
    let scheduler = db.scheduler(1);
    let lease = scheduler.transaction(db.scope, |r| {
        let op = r.create(&script(), [3; 32], 1)?;
        Ok(r.reserve_enrolled(op.id, &needs())?.lease)
    })?;
    let partition = || {
        db.owner()
            .batch_execute("UPDATE orion.placement_nodes SET valid_until='epoch'")
            .unwrap()
    };
    partition();
    assert_eq!(health(&mut owner, entry.id)?, Health::Suspect);
    assert_eq!(
        scheduler.transaction(db.scope, |r| r.renew(lease)),
        Err(Code::Forbidden)
    );
    refresh(&signer, &mut owner, &entry)?;
    assert_eq!(health(&mut owner, entry.id)?, Health::Healthy);
    partition();
    let late = challenge(&mut owner, entry.id)?;
    confirm_loss(&mut owner, entry.id)?;
    assert!(send(&mut owner, &entry, &signer, late).is_err());
    assert!(challenge(&mut owner, entry.id).is_err());
    assert_eq!(register_node(&mut owner, &entry), Err(Code::Conflict));
    assert_eq!(health(&mut owner, entry.id)?, Health::Lost);
    accounting(&db, 1);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn neither_application_nor_scheduler_can_manage_credentials() -> Result<()> {
    let db = Fixture::new();
    let signer = Signer::generate()?;
    let mut owner = db.owner();
    let entry = node(ONE);
    enroll(&mut owner, &entry, signer.public())?;
    let nonce = challenge(&mut owner, entry.id)?;
    for mut c in [db.limited(), db.scheduling()] {
        assert_eq!(challenge(&mut c, entry.id), Err(Code::Forbidden));
        assert_eq!(send(&mut c, &entry, &signer, nonce), Err(Code::Forbidden));
        assert_eq!(cordon(&mut c, entry.id, false), Err(Code::Forbidden));
    }
    assert_eq!(health(&mut owner, entry.id)?, Health::Enrolled);
    for column in [
        "node_key",
        "heartbeat_until",
        "last_heartbeat",
        "lost_at",
        "cordoned",
    ] {
        let role = format!("{}_scheduler", db.name);
        owner
            .batch_execute(&format!(
                "GRANT UPDATE ({column}) ON orion.placement_nodes TO {role}"
            ))
            .unwrap();
        assert_eq!(
            Pool::scheduler(vec![db.scheduling()]).err(),
            Some(Code::Forbidden)
        );
        owner
            .batch_execute(&format!(
                "REVOKE UPDATE ({column}) ON orion.placement_nodes FROM {role}"
            ))
            .unwrap();
        assert!(Pool::scheduler(vec![db.scheduling()]).is_ok());
    }
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn heartbeat_cannot_commit_if_verification_crosses_the_challenge_deadline() -> Result<()> {
    let db = Fixture::new();
    let mut owner = db.owner();
    let entry = node(ONE);
    let signer = Signer::generate()?;
    enroll(&mut owner, &entry, signer.public())?;
    let nonce = challenge(&mut owner, entry.id)?;
    owner
        .batch_execute(
            "CREATE FUNCTION orion.delay_report() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN PERFORM pg_sleep(0.3); RETURN NEW; END $$;
         CREATE TRIGGER slow_report AFTER UPDATE OF last_heartbeat ON orion.placement_nodes
             FOR EACH ROW EXECUTE FUNCTION orion.delay_report();
         UPDATE orion.placement_nodes SET heartbeat_until=clock_timestamp()+interval '150 ms'",
        )
        .unwrap();
    assert_eq!(
        send(&mut owner, &entry, &signer, nonce),
        Err(Code::StaleFence)
    );
    assert_eq!(health(&mut owner, entry.id)?, Health::Enrolled);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn v4_upgrade_preserves_reserved_capacity_without_inventing_authority() -> Result<()> {
    upgrade_prior_lease(4)
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn v6_upgrade_requires_new_grants_and_never_infers_storage_from_capabilities() -> Result<()> {
    upgrade_prior_lease(6)
}

fn upgrade_prior_lease(version: usize) -> Result<()> {
    let db = Fixture::at(version);
    let mut owner = db.owner();
    let entry = node(ONE);
    let node_id = Uuid::parse_str(&entry.id.to_string()[4..]).unwrap();
    let (_, op) = upgrade::seed_v2(&mut owner, false);
    let lease_id = Uuid::new_v4();
    // Use only v4 columns and literal accounting from one qualified slot.
    owner
        .execute(
            "INSERT INTO orion.placement_nodes
         (id,region,descriptor,cpu_millis,memory_mib,disk_mib,slots,
          used_cpu,used_memory,used_disk,used_slots,valid_until)
         VALUES ($1,$2,$3,1000,384,5,1,1000,384,5,1,clock_timestamp()+interval '60 seconds')",
            &[&node_id, &entry.region, &serde_json::json!(&entry)],
        )
        .unwrap();
    owner
        .execute(
            "UPDATE orion.sandboxes SET spec=$1,template_digest=$2,assigned_node_id=$3,
            assigned_region=$4,assignment_generation=generation,fencing_token=2,
            runtime_backend=2,resource_version=2",
            &[
                &serde_json::json!(spec()),
                &entry.template_digest.as_slice(),
                &node_id,
                &entry.region,
            ],
        )
        .unwrap();
    owner
        .batch_execute("UPDATE orion.sandbox_operations SET fencing_token=2")
        .unwrap();
    owner
        .execute(
            "INSERT INTO orion.sandbox_leases
         (tenant_id,project_id,id,sandbox_id,operation_id,node_id,generation,fencing_token,
          cpu_millis,memory_mib,disk_mib,expires_at)
         SELECT tenant_id,project_id,$1,sandbox_id,id,$2,generation,fencing_token,
                1000,384,5,clock_timestamp()+interval '30 seconds' FROM orion.sandbox_operations",
            &[&lease_id, &node_id],
        )
        .unwrap();
    accounting(&db, 1);
    migrate(&mut owner, LATEST)?;
    if version == 4 {
        db.grant_pages();
        assert_eq!(
            Pool::scheduler(vec![db.scheduling()]).err(),
            Some(Code::Forbidden)
        );
        db.grant_receipts();
    }
    assert_eq!(
        Pool::scheduler(vec![db.scheduling()]).err(),
        Some(Code::Forbidden)
    );
    db.grant_checkpoints();
    let unsigned: bool = owner
        .query_one(
            "SELECT n.node_key IS NULL AND n.last_heartbeat IS NULL AND l.pending_challenge IS NULL
             AND l.pending_until IS NULL AND NOT l.stored AND NOT l.retained_disk
             AND l.checkpoint IS NULL FROM orion.sandbox_leases l
             JOIN orion.placement_nodes n ON n.id=l.node_id",
            &[],
        )
        .unwrap()
        .get(0);
    assert!(unsigned);
    for change in [
        "retained_disk=true",
        "checkpoint=decode(repeat('01',32),'hex')",
        "stored=true,released_at=clock_timestamp(),checkpoint=decode(repeat('00',32),'hex')",
        "stored=true,released_at=clock_timestamp(),checkpoint=decode('01','hex')",
    ] {
        let err = owner
            .batch_execute(&format!("UPDATE orion.sandbox_leases SET {change}"))
            .unwrap_err();
        assert_eq!(
            err.code(),
            Some(&postgres::error::SqlState::CHECK_VIOLATION)
        );
    }
    assert_eq!(challenge(&mut owner, entry.id), Err(Code::NotFound));
    assert_eq!(
        enroll(&mut owner, &entry, Signer::generate()?.public()),
        Err(Code::Conflict)
    );
    register_node(&mut owner, &entry)?;
    let scheduler = db.scheduler(1);
    let lease = scheduler.transaction(db.scope, |r| r.assignment(op.id))?;
    assert_eq!(lease.id, lease_id);
    accounting(&db, 1);
    scheduler.transaction(db.scope, |r| r.release(lease))?;
    accounting(&db, 0);
    Ok(())
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn signed_and_manual_reservations_have_separate_admission_paths() -> Result<()> {
    let db = Fixture::new();
    let mut owner = db.owner();
    let signer = Signer::generate()?;
    let signed = node(ONE);
    let manual = node(ONE);
    let scheduler = db.scheduler(1);
    let fresh = || scheduler.transaction(db.scope, |r| r.create(&script(), [3; 32], 1));
    let op = fresh()?;
    enroll(&mut owner, &signed, signer.public())?;
    refresh(&signer, &mut owner, &signed)?;
    assert_eq!(
        scheduler.transaction(db.scope, |r| r.reserve(op.id, &needs())),
        Err(Code::Unavailable),
    );
    register_node(&mut owner, &manual)?;
    let lease = scheduler
        .transaction(db.scope, |r| r.reserve_enrolled(op.id, &needs()))?
        .lease;
    assert_eq!(lease.node, signed.id);
    let other = fresh()?;
    assert_eq!(
        scheduler.transaction(db.scope, |r| r.reserve_enrolled(other.id, &needs())),
        Err(Code::ResourceExhausted),
    );
    assert_eq!(
        scheduler
            .transaction(db.scope, |r| r.reserve(other.id, &needs()))?
            .lease
            .node,
        manual.id
    );
    Ok(())
}
