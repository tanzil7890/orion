//! Each dispatcher step uses a separate transaction. The inbox is the
//! durable audit index or reconciliation notification, never a VM command.
use crate::{Pool, Repository, Sandbox, database, models};
use orion_domain::{Scope, State};
use orion_errors::{Code, Result};
use orion_eventing::{Claim, Delivery, Event, Outbox, Topic};
use postgres::Row;
use uuid::Uuid;

type Check = fn(&Sandbox) -> Result<()>;

const CURRENT: &str = "SELECT id,operation_id,version,topic FROM orion.outbox
    WHERE tenant_id=$1 AND project_id=$2 AND id=$3 AND token=$4
      AND delivered_at IS NULL AND lease_until > clock_timestamp() FOR UPDATE";

const RECEIVE: &str = "INSERT INTO orion.inbox
    (tenant_id,project_id,event_id,topic,operation_id,version,superseded)
    SELECT tenant_id,project_id,id,topic,operation_id,version,$5
    FROM orion.outbox WHERE tenant_id=$1 AND project_id=$2 AND id=$3 AND token=$4
      AND delivered_at IS NULL AND lease_until > clock_timestamp()
    ON CONFLICT DO NOTHING";

const ACK: &str = "UPDATE orion.outbox o
    SET delivered_at=clock_timestamp(), token=NULL, lease_until=NULL
    WHERE tenant_id=$1 AND project_id=$2 AND id=$3 AND token=$4
      AND delivered_at IS NULL AND lease_until > clock_timestamp()
      AND EXISTS (SELECT FROM orion.inbox i
          WHERE i.tenant_id=$1 AND i.project_id=$2 AND i.event_id=o.id)";

pub(crate) fn topic_code(topic: Topic) -> i16 {
    match topic {
        Topic::Audit => 1,
        Topic::Reconcile => 2,
    }
}

fn decode(scope: Scope, row: &Row) -> Result<Event> {
    let op: Uuid = row.try_get("operation_id").map_err(database)?;
    let topic = match row.try_get::<_, i16>("topic").map_err(database)? {
        1 => Topic::Audit,
        2 => Topic::Reconcile,
        _ => return Err(Code::Internal),
    };
    Ok(Event {
        id: row.try_get("id").map_err(database)?,
        operation: format!("op_{op}").parse().map_err(|_| Code::Internal)?,
        scope,
        topic,
        version: row
            .try_get::<_, i64>("version")
            .map_err(database)?
            .try_into()
            .map_err(|_| Code::Internal)?,
    })
}

impl Repository<'_> {
    fn claim_event(
        &mut self,
        scope: Scope,
        filter: Option<(&'static str, &[u8])>,
    ) -> Result<Option<Claim>> {
        let token = Uuid::new_v4();
        let mut args: Vec<&(dyn postgres::types::ToSql + Sync)> = vec![&self.tenant, &self.project];
        let predicate;
        let (restriction, param) = if let Some((operations, ref digest)) = filter {
            args.push(digest);
            predicate = format!("AND EXISTS (SELECT 1 {operations} AND o.id=e.operation_id)");
            (predicate.as_str(), "$4")
        } else {
            ("", "$3")
        };
        args.push(&token);
        let sql = format!(
            "WITH candidate AS (
            SELECT id FROM orion.outbox e
            WHERE tenant_id=$1 AND project_id=$2 AND delivered_at IS NULL
              AND (lease_until IS NULL OR lease_until <= statement_timestamp())
              {restriction}
            ORDER BY queued_at, id LIMIT 1 FOR UPDATE OF e SKIP LOCKED
        )
        UPDATE orion.outbox o SET token={param}, lease_until=clock_timestamp()+interval '30 seconds'
        FROM candidate c WHERE o.tenant_id=$1 AND o.project_id=$2 AND o.id=c.id
        RETURNING o.id, o.operation_id, o.version, o.topic"
        );
        let row = self.tx.query_opt(&sql, &args).map_err(database)?;
        row.map(|row| {
            Ok(Claim {
                event: decode(scope, &row)?,
                token,
            })
        })
        .transpose()
    }

    fn check_claim(&mut self, claim: Claim) -> Result<()> {
        let row = self
            .tx
            .query_opt(
                CURRENT,
                &[&self.tenant, &self.project, &claim.event.id, &claim.token],
            )
            .map_err(database)?
            .ok_or(Code::StaleFence)?;
        if decode(claim.event.scope, &row)? != claim.event {
            return Err(Code::StaleFence);
        }
        Ok(())
    }

    fn receive(&mut self, claim: Claim, check: Option<Check>) -> Result<Delivery> {
        self.check_claim(claim)?;
        let event = claim.event;
        let superseded = if check.is_some() || event.topic == Topic::Reconcile {
            let (current, row) = self.lock_current(event.operation)?;
            if let Some(check) = check {
                check(&current)?;
            }
            let op = models::operation(&row)?;
            event.topic == Topic::Reconcile
                && (op.state != State::Pending || !Self::authorized(&current.lifecycle, &row, &op)?)
        } else {
            false
        };
        // Both unique keys and the exact source FK are checked by PostgreSQL
        // in the same write that makes the consumer's effect visible.
        let inserted = self
            .tx
            .execute(
                RECEIVE,
                &[
                    &self.tenant,
                    &self.project,
                    &event.id,
                    &claim.token,
                    &superseded,
                ],
            )
            .map_err(database)?;
        Ok(if inserted == 0 {
            // The claim may have expired while waiting for the sandbox.
            // Only a still-current claim can report a duplicate receipt.
            self.check_claim(claim)?;
            Delivery::Duplicate
        } else if superseded {
            Delivery::Superseded
        } else {
            Delivery::Applied
        })
    }

    fn acknowledge(&mut self, claim: Claim, check: Option<Check>) -> Result<()> {
        self.check_claim(claim)?;
        if let Some(check) = check {
            check(&self.lock_current(claim.event.operation)?.0)?;
        }
        let updated = self
            .tx
            .execute(
                ACK,
                &[&self.tenant, &self.project, &claim.event.id, &claim.token],
            )
            .map_err(database)?;
        if updated != 1 {
            return Err(Code::PreconditionFailed);
        }
        Ok(())
    }
}

impl Outbox for Pool {
    fn claim(&self, scope: Scope) -> Result<Option<Claim>> {
        self.transaction(scope, |repo| repo.claim_event(scope, None))
    }

    fn consume(&self, claim: Claim) -> Result<Delivery> {
        self.transaction(claim.event.scope, |repo| repo.receive(claim, None))
    }

    fn acknowledge(&self, claim: Claim) -> Result<()> {
        self.transaction(claim.event.scope, |repo| repo.acknowledge(claim, None))
    }
}

#[cfg(feature = "dev-model")]
mod model {
    use super::*;
    use crate::model::{OPERATIONS, check, digest};

    struct Model<'a>(&'a Pool);

    impl Pool {
        /// Filter before claiming. Recheck ownership under lock on each turn,
        /// including claims acquired by another dispatcher before a restart.
        pub fn model_outbox(&self) -> impl Outbox + '_ {
            Model(self)
        }
    }

    impl Model<'_> {
        fn transaction<T>(
            &self,
            scope: Scope,
            f: impl FnOnce(&mut Repository<'_>) -> Result<T>,
        ) -> Result<T> {
            self.0.transaction(scope, |r| {
                if r.scheduler {
                    return Err(Code::Forbidden);
                }
                f(r)
            })
        }
    }

    impl Outbox for Model<'_> {
        fn claim(&self, scope: Scope) -> Result<Option<Claim>> {
            self.transaction(scope, |r| {
                let claim = r.claim_event(scope, Some((OPERATIONS, &digest())))?;
                if let Some(c) = claim {
                    check(&r.lock_current(c.event.operation)?.0)?;
                }
                Ok(claim)
            })
        }

        fn consume(&self, claim: Claim) -> Result<Delivery> {
            self.transaction(claim.event.scope, |r| r.receive(claim, Some(check)))
        }

        fn acknowledge(&self, claim: Claim) -> Result<()> {
            self.transaction(claim.event.scope, |r| r.acknowledge(claim, Some(check)))
        }
    }
}
