use crate::{
    Repository, database,
    models::{self, uuid},
};
use orion_application::{IdempotencyKey, Mutation, Principal};
use orion_domain::{Kind, Operation, OperationId};
use orion_errors::{Code, Result};
use uuid::Uuid;

const RESERVE: &str = "INSERT INTO orion.idempotency_keys
    (tenant_id,project_id,actor,kind,target,key_digest,request_hash,operation_id)
    VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
    ON CONFLICT (tenant_id,project_id,actor,kind,target,key_digest) DO NOTHING";
const LOOKUP: &str = "SELECT request_hash,operation_id FROM orion.idempotency_keys
    WHERE tenant_id=$1 AND project_id=$2 AND actor=$3 AND kind=$4
    AND target IS NOT DISTINCT FROM $5 AND key_digest=$6";

impl Repository<'_> {
    /// Admit an authorized, validated mutation. The resolved digest belongs
    /// to the first accepted create, not to the client's retry identity.
    pub fn submit(
        &mut self,
        principal: Principal,
        key: &str,
        action: &Mutation,
        template_digest: Option<[u8; 32]>,
        now: u64,
    ) -> Result<Operation> {
        self.admit(principal, key, action, template_digest, now)
            .map(|(op, _)| op)
    }

    /// Return whether this call admitted a new intent, for transactional quotas.
    pub(crate) fn admit(
        &mut self,
        principal: Principal,
        key: &str,
        action: &Mutation,
        template_digest: Option<[u8; 32]>,
        now: u64,
    ) -> Result<(Operation, bool)> {
        self.change(|repo| {
            if repo.tenant != uuid(principal.scope.org)?
                || repo.project != uuid(principal.scope.project)?
            {
                return Err(Code::Forbidden);
            }
            let (key, hash) = IdempotencyKey::for_action(principal, key, action)?;
            let (kind, target) = key.route();
            if (kind == Kind::Create) != target.is_none()
                || template_digest.is_some() != target.is_none()
            {
                return Err(Code::InvalidArgument);
            }
            let actor = principal.identity.to_be_bytes();
            let digest = key.digest();
            let target = target.map(uuid).transpose()?;
            let kind = models::kind(kind);
            let id = OperationId::generate();
            // The scoped, deferred FK makes it impossible to commit a key
            // before its operation exists, even after an interrupted write.
            let inserted = repo
                .tx
                .execute(
                    RESERVE,
                    &[
                        &repo.tenant,
                        &repo.project,
                        &&actor[..],
                        &kind,
                        &target,
                        &&digest[..],
                        &&hash[..],
                        &uuid(id)?,
                    ],
                )
                .map_err(database)?;
            if inserted == 0 {
                // A separate statement gets a new READ COMMITTED snapshot when
                // another transaction just won the unique key race.
                let row = repo
                    .tx
                    .query_one(
                        LOOKUP,
                        &[
                            &repo.tenant,
                            &repo.project,
                            &&actor[..],
                            &kind,
                            &target,
                            &&digest[..],
                        ],
                    )
                    .map_err(database)?;
                if row
                    .try_get::<_, Vec<u8>>("request_hash")
                    .map_err(database)?
                    != hash
                {
                    return Err(Code::IdempotencyKeyReused);
                }
                let raw: Uuid = row.try_get("operation_id").map_err(database)?;
                let prior = format!("op_{raw}").parse().map_err(|_| Code::Internal)?;
                // Keep the sandbox-before-operation lock order even when
                // this retry precedes other writes in the same transaction.
                let (_, locked) = repo.lock_current(prior)?;
                let op = models::operation(&locked)?;
                if models::kind(op.kind) != kind
                    || (target.is_some() && target != Some(uuid(op.resource_id)?))
                {
                    return Err(Code::Internal);
                }
                repo.record_replay(&op)?;
                return Ok((op, false));
            }
            match (action, template_digest) {
                (Mutation::Create(spec), Some(digest)) => repo.insert(id, spec, digest, now),
                (
                    Mutation::Change {
                        target,
                        kind,
                        version,
                    },
                    None,
                ) => repo.request_with_id(id, *target, *kind, *version, now),
                _ => Err(Code::InvalidArgument),
            }
            .map(|op| (op, true))
        })
    }
}
