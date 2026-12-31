//! Owner-controlled node enrollment and authenticated capability reports.
use crate::{LIMITS, commit, database, models::uuid, placement};
use orion_domain::{NodeId, RequestId};
use orion_errors::{Code, Result};
use orion_placement::Node;
use orion_protocol::activation::{Report, verify};
use postgres::{Client, Transaction};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    Enrolled,
    Healthy,
    Draining,
    Unhealthy,
    Suspect,
    Lost,
}

fn write(
    owner: &mut Client,
    action: impl FnOnce(&mut Transaction<'_>) -> Result<()>,
) -> Result<()> {
    let mut tx = owner.transaction().map_err(database)?;
    tx.batch_execute(LIMITS).map_err(database)?;
    action(&mut tx)?;
    tx.commit().map_err(commit)
}

/// Pin a unique public key and operator-verified capacity. Neither the
/// legacy inventory path nor a second enrollment may replace an identity.
pub fn enroll(owner: &mut Client, node: &Node, key: [u8; 32]) -> Result<()> {
    if key == [0; 32] || !node.kvm {
        return Err(Code::InvalidArgument);
    }
    write(owner, |tx| placement::install(tx, node, Some(&key)))
}

/// Reissuing a challenge cancels the previous one, including after restart.
pub fn challenge(owner: &mut Client, id: NodeId) -> Result<RequestId> {
    let nonce = RequestId::generate();
    write(owner, |tx| {
        if tx
            .execute(
                "UPDATE orion.placement_nodes SET heartbeat_challenge=$2,
                 heartbeat_until=clock_timestamp()+interval '5 seconds'
             WHERE id=$1 AND node_key IS NOT NULL AND lost_at IS NULL",
                &[&uuid(id)?, &uuid(nonce)?],
            )
            .map_err(database)?
            != 1
        {
            return Err(Code::NotFound);
        }
        Ok(())
    })?;
    Ok(nonce)
}

/// Accept only the verified signer's report on its own live challenge.
/// Freshness ends 15 seconds from issue, including transit and lock waits.
/// No heartbeat extends an existing sandbox lease.
pub fn heartbeat(owner: &mut Client, key: [u8; 32], bytes: &[u8]) -> Result<()> {
    let Report {
        node,
        challenge: nonce,
    } = verify::<Report>(key, bytes)?;
    node.validate()?;
    let id = uuid(node.id)?;
    let descriptor = serde_json::to_value(node).map_err(|_| Code::Internal)?;
    write(owner, |tx| {
        // Acquire the row lock first, so the expiry predicate below sees
        // database time AFTER any concurrent inventory update.
        let deadline = tx
            .query_opt(
                "SELECT heartbeat_until FROM orion.placement_nodes
             WHERE id=$1 AND node_key=$2 AND lost_at IS NULL FOR UPDATE",
                &[&id, &&key[..]],
            )
            .map_err(database)?
            .ok_or(Code::Unauthenticated)?
            .try_get::<_, Option<std::time::SystemTime>>(0)
            .map_err(database)?
            .ok_or(Code::StaleFence)?;
        let changed = tx.execute(
            "UPDATE orion.placement_nodes
             SET descriptor=CASE WHEN cordoned THEN $2::jsonb || '{\"draining\":true}'::jsonb
                                 ELSE $2 END,
                 last_heartbeat=clock_timestamp(), valid_until=heartbeat_until+interval '10 seconds',
                 heartbeat_challenge=NULL, heartbeat_until=NULL
             WHERE id=$1 AND heartbeat_challenge=$3 AND heartbeat_until>clock_timestamp()
               AND descriptor - ARRAY['healthy','draining','hints']
                 = $2::jsonb - ARRAY['healthy','draining','hints']",
            &[&id, &descriptor, &uuid(nonce)?],
        ).map_err(database)?;
        // A trigger or slow write can consume the remaining challenge
        // lifetime. Recheck the original deadline immediately before commit.
        if changed != 1
            || tx
                .query_opt(
                    "SELECT 1 WHERE $1::timestamptz>clock_timestamp()",
                    &[&deadline],
                )
                .map_err(database)?
                .is_none()
        {
            return Err(Code::StaleFence);
        }
        Ok(())
    })
}

/// Cordon blocks new reservations immediately. Clearing it still requires
/// a fresh report so an operator cannot silently clear a node's own drain.
pub fn cordon(owner: &mut Client, id: NodeId, enabled: bool) -> Result<()> {
    write(owner, |tx| {
        if tx
            .execute(
                "UPDATE orion.placement_nodes SET cordoned=$2,
                 descriptor=CASE WHEN $2 THEN descriptor || '{\"draining\":true}'::jsonb
                                 ELSE descriptor END,
                 heartbeat_challenge=NULL, heartbeat_until=NULL
             WHERE id=$1 AND node_key IS NOT NULL AND lost_at IS NULL",
                &[&uuid(id)?, &enabled],
            )
            .map_err(database)?
            != 1
        {
            return Err(Code::NotFound);
        }
        Ok(())
    })
}

/// Operator only, after independent confirmation. A heartbeat timeout
/// alone yields Suspect. Loss never releases reserved capacity early.
pub fn confirm_loss(owner: &mut Client, id: NodeId) -> Result<()> {
    write(owner, |tx| {
        if tx
            .execute(
                "UPDATE orion.placement_nodes SET lost_at=clock_timestamp(), valid_until='epoch',
                 heartbeat_challenge=NULL, heartbeat_until=NULL
             WHERE id=$1 AND last_heartbeat IS NOT NULL AND lost_at IS NULL
                 AND valid_until<=clock_timestamp()",
                &[&uuid(id)?],
            )
            .map_err(database)?
            != 1
        {
            return Err(Code::PreconditionFailed);
        }
        Ok(())
    })
}

pub fn health(owner: &mut Client, id: NodeId) -> Result<Health> {
    let row = owner
        .query_opt(
            "SELECT lost_at IS NOT NULL AS lost, last_heartbeat IS NULL AS awaiting_report,
                valid_until<=clock_timestamp() AS expired,
                healthy, draining FROM orion.placement_nodes WHERE id=$1 AND node_key IS NOT NULL",
            &[&uuid(id)?],
        )
        .map_err(database)?
        .ok_or(Code::NotFound)?;
    let flag = |name: &str| row.try_get::<_, bool>(name).map_err(database);
    Ok(if flag("lost")? {
        Health::Lost
    } else if flag("awaiting_report")? {
        Health::Enrolled
    } else if flag("expired")? {
        Health::Suspect
    } else if !flag("healthy")? {
        Health::Unhealthy
    } else if flag("draining")? {
        Health::Draining
    } else {
        Health::Healthy
    })
}
