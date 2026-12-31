//! Regional inventory and capacity. Node counters span all tenant scopes.
//! Candidate scores are advisory. The guarded UPDATE is the admission point.
use crate::{Repository, Sandbox, database, models::uuid};
use orion_errors::{Code, Result};
use orion_placement::{Decision, Node, Requirements, Resources, evaluate};
use postgres::{Client, Row};
use serde_json::Value;
use std::cmp::Reverse;
use std::collections::BTreeSet;
use uuid::Uuid;

const REGISTER: &str = "INSERT INTO orion.placement_nodes AS n
    (id,region,descriptor,cpu_millis,memory_mib,disk_mib,slots,node_key,cordoned,valid_until)
    VALUES ($1,$2,$3,$4,$5,$6,$7,$8,
            $8::bytea IS NOT NULL AND ($3::jsonb->>'draining')::boolean,
            CASE WHEN $8 IS NULL THEN clock_timestamp()+interval '60 seconds'
                 ELSE 'epoch'::timestamptz END)
    ON CONFLICT (id) DO UPDATE SET valid_until=clock_timestamp()+interval '60 seconds',
        descriptor=excluded.descriptor
    WHERE n.node_key IS NULL AND excluded.node_key IS NULL
      AND n.descriptor - ARRAY['healthy','draining','hints']
        = excluded.descriptor - ARRAY['healthy','draining','hints']";

/// Install a trusted inventory entry or refresh its health, drain flag and
/// scoring hints. Only the inventory owner can do this. A refresh never
/// changes capacity or extends a previously issued lease.
pub fn register_node(owner: &mut Client, node: &Node) -> Result<()> {
    install(owner, node, None)
}

pub(crate) fn install(
    owner: &mut impl postgres::GenericClient,
    node: &Node,
    key: Option<&[u8]>,
) -> Result<()> {
    node.validate()?;
    let c = node.capacity;
    let changed = owner
        .execute(
            REGISTER,
            &[
                &uuid(node.id)?,
                &node.region,
                &serde_json::to_value(node).map_err(|_| Code::Internal)?,
                &i64::from(c.cpu_millis),
                &i64::from(c.memory_mib),
                &i64::from(c.disk_mib),
                &i64::from(c.slots),
                &key,
            ],
        )
        .map_err(database)?;
    if changed != 1 {
        return Err(Code::Conflict);
    }
    Ok(())
}

const INVENTORY: &str = "SELECT id,descriptor,region,cpu_millis,memory_mib,disk_mib,slots,
    used_cpu,used_memory,used_disk,used_slots,
    EXISTS (SELECT FROM orion.sandbox_leases l WHERE l.tenant_id=$2 AND l.project_id=$3
            AND l.node_id=n.id AND l.released_at IS NULL) AS occupied
    FROM orion.placement_nodes n
    WHERE region=$1 AND valid_until>statement_timestamp()
      AND (node_key IS NOT NULL)=$4 ORDER BY id LIMIT 257";

fn read(row: &Row) -> Result<(Node, Resources)> {
    let raw: Value = row.try_get("descriptor").map_err(database)?;
    let node: Node = serde_json::from_value(raw).map_err(|_| Code::Internal)?;
    let number = |field: &str| -> Result<u32> {
        row.try_get::<_, i64>(field)
            .map_err(database)?
            .try_into()
            .map_err(|_| Code::Internal)
    };
    let capacity = Resources {
        cpu_millis: number("cpu_millis")?,
        memory_mib: number("memory_mib")?,
        disk_mib: number("disk_mib")?,
        slots: number("slots")?,
    };
    if node.capacity != capacity
        || uuid(node.id)? != row.try_get::<_, Uuid>("id").map_err(database)?
        || node.region != row.try_get::<_, String>("region").map_err(database)?
    {
        return Err(Code::Internal);
    }
    Ok((
        node,
        Resources {
            cpu_millis: number("used_cpu")?,
            memory_mib: number("used_memory")?,
            disk_mib: number("used_disk")?,
            slots: number("used_slots")?,
        },
    ))
}

const TAKE: &str = "UPDATE orion.placement_nodes SET used_cpu=used_cpu+$2,
    used_memory=used_memory+$3,used_disk=used_disk+$4,used_slots=used_slots+1
    WHERE id=$1 AND descriptor=$5 AND healthy AND NOT draining AND valid_until>clock_timestamp()
      AND (node_key IS NOT NULL)=$6
      AND $2<=cpu_millis-used_cpu AND $3<=memory_mib-used_memory
      AND $4<=disk_mib-used_disk AND used_slots<slots";

impl Repository<'_> {
    pub(crate) fn take_capacity(
        &mut self,
        sandbox: &Sandbox,
        needs: &Requirements,
        enrolled: bool,
    ) -> Result<(Node, Decision)> {
        needs.validate()?;
        let rows = self
            .tx
            .query(
                INVENTORY,
                &[&needs.region, &self.tenant, &self.project, &enrolled],
            )
            .map_err(database)?;
        // Refuse a partial inventory rather than silently excluding nodes.
        if rows.len() > 256 {
            return Err(Code::ResourceExhausted);
        }
        let mut occupied_domains = BTreeSet::new();
        let mut eligible = Vec::new();
        let mut rejection = None;
        for row in rows {
            let (node, used) = read(&row)?;
            // Stored mode exposes no file or network capabilities. The
            // shared placement filter also checks the mandatory base set.
            use orion_domain::Capability;
            if enrolled
                && sandbox
                    .spec
                    .required()
                    .contains(&Capability::DurableCheckpoint)
                && (node.capabilities.contains(&Capability::Filesystem)
                    || node.capabilities.contains(&Capability::NetworkProxy))
            {
                rejection.get_or_insert(Code::UnsupportedCapability);
                continue;
            }
            let occupied: bool = row.try_get("occupied").map_err(database)?;
            if occupied {
                occupied_domains.insert(node.failure_domain.clone());
            }
            match evaluate(&node, used, &sandbox.spec, sandbox.template_digest, needs) {
                Ok(decision) => eligible.push((node, decision, occupied)),
                Err(reason) => {
                    if rejection.is_none() || reason.code() == Code::ResourceExhausted {
                        rejection = Some(reason.code());
                    }
                }
            }
        }
        for (node, d, occupied) in &mut eligible {
            *d = d.with_project_load(*occupied, occupied_domains.contains(&node.failure_domain));
        }
        eligible.sort_by_key(|(node, d, _)| (Reverse(d.score), node.id));
        for (node, decision, _) in eligible {
            let r = decision.resources;
            let changed = self
                .tx
                .execute(
                    TAKE,
                    &[
                        &uuid(node.id)?,
                        &i64::from(r.cpu_millis),
                        &i64::from(r.memory_mib),
                        &i64::from(r.disk_mib),
                        &serde_json::to_value(&node).map_err(|_| Code::Internal)?,
                        &enrolled,
                    ],
                )
                .map_err(database)?;
            if changed == 1 {
                return Ok((node, decision));
            }
            rejection = Some(Code::ResourceExhausted);
        }
        Err(rejection.unwrap_or(Code::Unavailable))
    }
}
