//! Small immutable development catalog. Metadata publication never creates
//! a VM. The trusted control adapter verifies the exact builder envelope.
//! Each project has at most 64 revisions and 4,096 lifetime retention pins.
mod retention;
use crate::{Repository, database, models::uuid};
use orion_application::Principal;
pub use orion_artifacts::Digest;
use orion_domain::{ResourceVersion, Scope};
use orion_errors::{Code, Result};
use postgres::Row;
use serde::Serialize;
use sha2::{Digest as _, Sha256};

const RECORD: &str = "SELECT revision,image_id,snapshot,name,sequence,state,resource_version,
    envelope IS NOT NULL AS retained FROM orion.template_revisions
    WHERE tenant_id=$1 AND project_id=$2";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Metadata {
    pub revision: Digest,
    pub image_id: Digest,
    pub snapshot: Digest,
    pub name: String,
    pub sequence: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Record {
    #[serde(flatten)]
    pub metadata: Metadata,
    pub state: State,
    pub resource_version: ResourceVersion,
    pub retained: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Built,
    Draft,
    Testing,
    Published,
    Deprecated,
    Revoked,
}

impl State {
    fn label(self) -> &'static str {
        match self {
            Self::Built => "built",
            Self::Draft => "draft",
            Self::Testing => "testing",
            Self::Published => "published",
            Self::Deprecated => "deprecated",
            Self::Revoked => "revoked",
        }
    }
    fn allows(self, next: Self) -> bool {
        use State::*;
        matches!(
            (self, next),
            (Built, Draft)
                | (Draft, Testing)
                | (Testing, Published)
                | (Published, Deprecated)
                | (Draft | Testing | Published | Deprecated, Revoked)
        )
    }
}

impl Record {
    fn read(row: Row) -> Result<Self> {
        use State::*;
        let state: &str = row.try_get("state").map_err(database)?;
        Ok(Self {
            state: [Built, Draft, Testing, Published, Deprecated, Revoked]
                .into_iter()
                .find(|s| s.label() == state)
                .ok_or(Code::Internal)?,
            resource_version: ResourceVersion::new(
                row.try_get::<_, i64>("resource_version")
                    .map_err(database)?
                    .try_into()
                    .map_err(|_| Code::Internal)?,
            )?,
            retained: row.try_get("retained").map_err(database)?,
            metadata: Metadata {
                revision: row
                    .try_get::<_, &str>("revision")
                    .map_err(database)?
                    .parse()?,
                image_id: row
                    .try_get::<_, &str>("image_id")
                    .map_err(database)?
                    .parse()?,
                snapshot: row
                    .try_get::<_, &str>("snapshot")
                    .map_err(database)?
                    .parse()?,
                name: row.try_get("name").map_err(database)?,
                sequence: row
                    .try_get::<_, i32>("sequence")
                    .map_err(database)?
                    .try_into()
                    .map_err(|_| Code::Internal)?,
            },
        })
    }
}

pub enum Change {
    Build(Vec<u8>),
    Draft(Digest),
    Transition(Digest, ResourceVersion, State),
}

impl Change {
    fn hashes(&self, actor: u64, key: &str) -> Result<([u8; 32], [u8; 32])> {
        if !(16..=128).contains(&key.len())
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        {
            return Err(Code::InvalidArgument);
        }
        let mut route = Sha256::new();
        route.update(b"orion:template:request:v1\0");
        route.update(actor.to_be_bytes());
        let mut body = Sha256::new();
        body.update(b"orion:template:input:v1\0");
        match self {
            Self::Build(bytes) => {
                if !(1..=16384).contains(&bytes.len()) {
                    return Err(Code::InvalidArgument);
                }
                route.update(b"build");
                body.update(bytes);
            }
            Self::Draft(id) => {
                route.update(b"draft");
                body.update(id.as_bytes());
            }
            Self::Transition(id, version, state) => {
                if matches!(state, State::Built | State::Draft) {
                    return Err(Code::InvalidArgument);
                }
                route.update(state.label());
                route.update(id.as_bytes());
                body.update(version.get().to_be_bytes());
            }
        }
        route.update([0]);
        route.update(key);
        Ok((route.finalize().into(), body.finalize().into()))
    }
}

impl Repository<'_> {
    fn check_scope(&self, scope: Scope) -> Result<()> {
        if self.tenant != uuid(scope.org)? || self.project != uuid(scope.project)? {
            return Err(Code::Forbidden);
        }
        Ok(())
    }

    // Lock order is the same for ingestion, promotion, revocation, pinning
    // and collection. Never keep a transaction open during external work.
    fn lock_catalog(&mut self) -> Result<()> {
        if self.scheduler {
            return Err(Code::Forbidden);
        }
        self.tx
            .query_one(
                "SELECT pg_advisory_xact_lock(hashtextextended($1::uuid::text,33))",
                &[&self.project],
            )
            .map_err(database)?;
        Ok(())
    }

    pub fn catalog(&mut self) -> Result<Vec<Record>> {
        let rows = self
            .tx
            .query(
                &format!("{RECORD} ORDER BY name,sequence LIMIT 65"),
                &[&self.tenant, &self.project],
            )
            .map_err(database)?;
        if rows.len() > 64 {
            return Err(Code::ResourceExhausted);
        }
        rows.into_iter().map(Record::read).collect()
    }

    pub fn catalog_record(&mut self, id: Digest) -> Result<Record> {
        let row = self
            .tx
            .query_opt(
                &format!("{RECORD} AND revision=$3"),
                &[&self.tenant, &self.project, &id.to_string()],
            )
            .map_err(database)?
            .ok_or(Code::NotFound)?;
        Record::read(row)
    }

    /// Bind a durable retry to the actor and normalized mutation. Replays
    /// return current metadata, never a fresh permission to activate.
    pub fn submit_catalog(
        &mut self,
        caller: Principal,
        key: &str,
        action: Change,
        verify: impl Fn(&[u8]) -> Result<(Scope, Metadata)>,
    ) -> Result<Record> {
        self.change(|r| {
            r.check_scope(caller.scope)?;
            let (key, body) = action.hashes(caller.identity, key)?;
            r.lock_catalog()?;
            if let Some(prior) =
                r.tx.query_opt(
                    "SELECT request_hash,revision FROM orion.template_requests
                 WHERE tenant_id=$1 AND project_id=$2 AND key_digest=$3",
                    &[&r.tenant, &r.project, &&key[..]],
                )
                .map_err(database)?
            {
                if prior.try_get::<_, &[u8]>(0).map_err(database)? != body {
                    return Err(Code::IdempotencyKeyReused);
                }
                return r.catalog_record(prior.try_get::<_, &str>(1).map_err(database)?.parse()?);
            }
            let id = match action {
                Change::Build(bytes) => {
                    let (scope, metadata) = verify(&bytes)?;
                    r.check_scope(scope)?;
                    r.insert_build(&metadata, &bytes)?;
                    metadata.revision
                }
                Change::Draft(id) => {
                    r.transition(id, ResourceVersion::FIRST, State::Draft, verify)?;
                    id
                }
                Change::Transition(id, version, state) => {
                    r.transition(id, version, state, verify)?;
                    id
                }
            };
            r.tx.execute(
                "INSERT INTO orion.template_requests
                (tenant_id,project_id,key_digest,request_hash,revision) VALUES ($1,$2,$3,$4,$5)",
                &[
                    &r.tenant,
                    &r.project,
                    &&key[..],
                    &&body[..],
                    &id.to_string(),
                ],
            )
            .map_err(database)?;
            r.catalog_record(id)
        })
    }

    fn insert_build(&mut self, m: &Metadata, bytes: &[u8]) -> Result<()> {
        let sequence = i32::try_from(m.sequence).map_err(|_| Code::InvalidArgument)?;
        if self.catalog()?.len() >= 64 {
            return Err(Code::ResourceExhausted);
        }
        self.tx
            .execute(
                "INSERT INTO orion.template_revisions
            (tenant_id,project_id,revision,image_id,snapshot,name,sequence,envelope,envelope_hash)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8,sha256($8))",
                &[
                    &self.tenant,
                    &self.project,
                    &m.revision.to_string(),
                    &m.image_id.to_string(),
                    &m.snapshot.to_string(),
                    &m.name,
                    &sequence,
                    &bytes,
                ],
            )
            .map_err(database)?;
        Ok(())
    }

    fn verified_envelope(
        &mut self,
        expected: &Metadata,
        verify: impl Fn(&[u8]) -> Result<(Scope, Metadata)>,
    ) -> Result<Vec<u8>> {
        let bytes = self
            .tx
            .query_one(
                "SELECT envelope FROM orion.template_revisions
            WHERE tenant_id=$1 AND project_id=$2 AND revision=$3",
                &[&self.tenant, &self.project, &expected.revision.to_string()],
            )
            .map_err(database)?
            .try_get::<_, Option<Vec<u8>>>(0)
            .map_err(database)?
            .ok_or(Code::NotFound)?;
        let (scope, actual) = verify(&bytes)?;
        self.check_scope(scope)?;
        if actual != *expected {
            return Err(Code::IncompatibleTemplate);
        }
        Ok(bytes)
    }

    fn transition(
        &mut self,
        id: Digest,
        expected: ResourceVersion,
        next: State,
        verify: impl Fn(&[u8]) -> Result<(Scope, Metadata)>,
    ) -> Result<()> {
        let old = self.catalog_record(id)?;
        if expected != old.resource_version {
            return Err(Code::PreconditionFailed);
        }
        if !old.state.allows(next) {
            return Err(Code::Conflict);
        }
        // A revoked key or failed verifier must never prevent a withdrawal.
        if matches!(next, State::Draft | State::Testing | State::Published) {
            self.verified_envelope(&old.metadata, verify)?;
        }
        if next == State::Published {
            let name = &old.metadata.name;
            let prior: i32 = self
                .tx
                .query_one(
                    "SELECT coalesce(max(sequence),0)
                FROM orion.template_revisions WHERE tenant_id=$1 AND project_id=$2
                AND name=$3 AND published_once",
                    &[&self.tenant, &self.project, name],
                )
                .map_err(database)?
                .try_get(0)
                .map_err(database)?;
            if old.metadata.sequence <= prior as u64 {
                return Err(Code::StaleFence);
            }
            self.tx
                .execute(
                    "UPDATE orion.template_revisions SET state='deprecated',
                resource_version=resource_version+1
                WHERE tenant_id=$1 AND project_id=$2 AND name=$3 AND state='published'",
                    &[&self.tenant, &self.project, name],
                )
                .map_err(database)?;
        }
        let rows = self
            .tx
            .execute(
                "UPDATE orion.template_revisions SET state=$4,
            published_once=published_once OR $4='published',resource_version=resource_version+1
            WHERE tenant_id=$1 AND project_id=$2 AND revision=$3 AND resource_version=$5",
                &[
                    &self.tenant,
                    &self.project,
                    &id.to_string(),
                    &next.label(),
                    &crate::repository::counter(expected.get())?,
                ],
            )
            .map_err(database)?;
        if rows != 1 {
            return Err(Code::PreconditionFailed);
        }
        Ok(())
    }
}
