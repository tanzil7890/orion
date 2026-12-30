use crate::{
    Repository, database,
    models::{self, uuid},
    repository::counter,
};
use orion_domain::{Operation, OperationId, State};
use orion_errors::{Code, Result};
use orion_eventing::Topic;
use orion_state_machine::Event;
use serde::Deserialize;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Imported,
    Pending,
    Dispatch,
    Cancel,
    Uncertain,
    Success,
    Failure,
    Replay,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub sequence: u64,
    pub reason: Reason,
    pub state: State,
    pub error: Option<Code>,
    pub recorded_ms: u64,
}

const APPEND: &str = "INSERT INTO orion.operation_events
    (tenant_id,project_id,operation_id,sequence,reason,state,error_code)
    VALUES ($1,$2,$3,$4,$5,$6,$7)";
const ENQUEUE: &str = "INSERT INTO orion.outbox
    (tenant_id,project_id,id,operation_id,version,topic) VALUES ($1,$2,$3,$4,$5,$6)";

impl Repository<'_> {
    /// Read in operation order even when timestamps tie or deliveries reorder.
    pub fn history(&mut self, id: OperationId, after: u64, limit: u16) -> Result<Vec<Entry>> {
        if !(1..=256).contains(&limit) {
            return Err(Code::InvalidArgument);
        }
        self.operation(id)?;
        let rows = self
            .tx
            .query(
                "SELECT sequence,reason,state,error_code,
                (extract(epoch FROM recorded_at)*1000)::bigint AS recorded_ms
             FROM orion.operation_events
             WHERE tenant_id=$1 AND project_id=$2 AND operation_id=$3 AND sequence>$4
             ORDER BY sequence LIMIT $5",
                &[
                    &self.tenant,
                    &self.project,
                    &uuid(id)?,
                    &counter(after)?,
                    &i64::from(limit),
                ],
            )
            .map_err(database)?;
        rows.iter()
            .map(|row| {
                let state = models::read_state(row.try_get("state").map_err(database)?)?;
                let reason: String = row.try_get("reason").map_err(database)?;
                Ok(Entry {
                    sequence: row
                        .try_get::<_, i64>("sequence")
                        .map_err(database)?
                        .try_into()
                        .map_err(|_| Code::Internal)?,
                    reason: serde_json::from_value(reason.into()).map_err(|_| Code::Internal)?,
                    state,
                    error: models::read_error(state, row.try_get("error_code").map_err(database)?)?,
                    recorded_ms: row
                        .try_get::<_, i64>("recorded_ms")
                        .map_err(database)?
                        .try_into()
                        .map_err(|_| Code::Internal)?,
                })
            })
            .collect()
    }

    // The writer already inserted or locked the operation row. A resource
    // version or timestamp would conflate distinct attempts and transitions.
    fn last_sequence(&mut self, op: &Operation) -> Result<i64> {
        let row = self
            .tx
            .query_opt(
                "SELECT sequence FROM orion.operation_events
                WHERE tenant_id=$1 AND project_id=$2 AND operation_id=$3
                ORDER BY sequence DESC LIMIT 1",
                &[&self.tenant, &self.project, &uuid(op.id)?],
            )
            .map_err(database)?;
        match row {
            Some(row) => row.try_get(0).map_err(database),
            None => {
                // Version 2 had only the current operation. Record that fact
                // once without manufacturing a historical command.
                self.append(op, 1, "imported")?;
                Ok(1)
            }
        }
    }

    fn append(&mut self, op: &Operation, sequence: i64, reason: &str) -> Result<()> {
        let count = self
            .tx
            .execute(
                APPEND,
                &[
                    &self.tenant,
                    &self.project,
                    &uuid(op.id)?,
                    &sequence,
                    &reason,
                    &models::state(op.state),
                    &op.error.map(models::code).transpose()?,
                ],
            )
            .map_err(database)?;
        if count != 1 {
            return Err(Code::Internal);
        }
        Ok(())
    }

    fn queue(&mut self, op: &Operation, version: i64, topic: Topic) -> Result<()> {
        let count = self
            .tx
            .execute(
                ENQUEUE,
                &[
                    &self.tenant,
                    &self.project,
                    &Uuid::now_v7(),
                    &uuid(op.id)?,
                    &version,
                    &crate::outbox::topic_code(topic),
                ],
            )
            .map_err(database)?;
        if count != 1 {
            return Err(Code::Internal);
        }
        Ok(())
    }

    pub(crate) fn record_initial(&mut self, op: &Operation) -> Result<()> {
        self.append(op, 1, "pending")?;
        self.queue(op, 1, Topic::Audit)?;
        self.queue(op, 1, Topic::Reconcile)
    }

    pub(crate) fn record_replay(&mut self, op: &Operation) -> Result<()> {
        let seq = self
            .last_sequence(op)?
            .checked_add(1)
            .ok_or(Code::ResourceExhausted)?;
        self.append(op, seq, "replay")
    }

    pub(crate) fn record_transition(
        &mut self,
        prior: &Operation,
        op: &Operation,
        event: Event,
    ) -> Result<()> {
        let seq = self
            .last_sequence(prior)?
            .checked_add(1)
            .ok_or(Code::ResourceExhausted)?;
        let reason = match event {
            Event::Dispatch => "dispatch",
            Event::Success => "success",
            Event::Cancel => "cancel",
            Event::Failure(Code::OutcomeUnknown) | Event::Uncertain => "uncertain",
            Event::Failure(_) => "failure",
        };
        self.append(op, seq, reason)?;
        self.queue(op, seq, Topic::Audit)
    }
}
