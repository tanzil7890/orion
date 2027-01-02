use crate::{LIMITS, commit, database, models::uuid};
use orion_domain::Scope;
use orion_errors::{Code, Result};
use postgres::Client;
use sha2::{Digest, Sha256};

const STEPS: &[&str] = &[
    include_str!("../../../migrations/control/0001_control.sql"),
    include_str!("../../../migrations/control/0002_placement.sql"),
    include_str!("../../../migrations/control/0003_events.sql"),
    include_str!("../../../migrations/control/0004_placement_leases.sql"),
    include_str!("../../../migrations/control/0005_node_authority.sql"),
    include_str!("../../../migrations/control/0006_sandbox_pages.sql"),
    include_str!("../../../migrations/control/0007_managed_checkpoints.sql"),
    include_str!("../../../migrations/control/0008_template_catalog.sql"),
];
pub const LATEST: usize = STEPS.len();

/// Run with a separate schema owner. Serializes startup and validates the
/// entire applied prefix. A lower target never rolls the database back.
pub fn migrate(owner: &mut Client, target: usize) -> Result<()> {
    if !(1..=LATEST).contains(&target) {
        return Err(Code::InvalidArgument);
    }
    let mut tx = owner.transaction().map_err(database)?;
    tx.batch_execute(LIMITS).map_err(database)?;
    tx.batch_execute(
        "SELECT pg_advisory_xact_lock(1330792783, 24);
        CREATE SCHEMA IF NOT EXISTS orion;
        CREATE TABLE IF NOT EXISTS orion.schema_migrations (
            version integer PRIMARY KEY CHECK(version > 0),
            digest bytea NOT NULL CHECK(octet_length(digest) = 32),
            applied_at timestamptz NOT NULL DEFAULT clock_timestamp()
        );",
    )
    .map_err(database)?;
    let start = prefix(&mut tx)?;
    if start > target {
        return Err(Code::PreconditionFailed);
    }
    for (i, sql) in STEPS[..target].iter().enumerate().skip(start) {
        let version = (i + 1) as i32;
        let digest = Sha256::digest(sql.as_bytes()).to_vec();
        tx.batch_execute(sql).map_err(database)?;
        tx.execute(
            "INSERT INTO orion.schema_migrations (version,digest) VALUES ($1,$2)",
            &[&version, &digest],
        )
        .map_err(database)?;
    }
    tx.commit().map_err(commit)
}

fn prefix(client: &mut impl postgres::GenericClient) -> Result<usize> {
    let applied = client
        .query(
            "SELECT version,digest FROM orion.schema_migrations ORDER BY version LIMIT $1",
            &[&((LATEST + 1) as i64)],
        )
        .map_err(database)?;
    if applied.len() > LATEST {
        return Err(Code::PreconditionFailed);
    }
    for (i, row) in applied.iter().enumerate() {
        if row.try_get::<_, i32>(0).map_err(database)? != (i + 1) as i32
            || row.try_get::<_, Vec<u8>>(1).map_err(database)?
                != Sha256::digest(STEPS[i].as_bytes()).to_vec()
        {
            return Err(Code::PreconditionFailed);
        }
    }
    Ok(applied.len())
}

pub(crate) fn check(client: &mut Client) -> Result<()> {
    if prefix(client)? != LATEST {
        return Err(Code::PreconditionFailed);
    }
    Ok(())
}

/// Trusted provisioning only. A project can never change owners here.
pub fn provision(owner: &mut Client, scope: Scope) -> Result<()> {
    let tenant = uuid(scope.org)?;
    let project = uuid(scope.project)?;
    let mut tx = owner.transaction().map_err(database)?;
    tx.batch_execute(LIMITS).map_err(database)?;
    tx.execute(
        "INSERT INTO orion.organizations(id) VALUES($1) ON CONFLICT DO NOTHING",
        &[&tenant],
    )
    .map_err(database)?;
    tx.execute(
        "INSERT INTO orion.projects(tenant_id,id) VALUES($1,$2)
                ON CONFLICT (tenant_id,id) DO NOTHING",
        &[&tenant, &project],
    )
    .map_err(database)?;
    tx.commit().map_err(commit)
}
