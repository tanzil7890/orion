use crate::{LIMITS, Repository, commit, database, models::uuid};
use orion_domain::Scope;
use orion_errors::{Code, Result};
use postgres::Client;
use std::sync::{Mutex, TryLockError};

/// A small, fixed set of dedicated blocking connections. The caller selects
/// transport and credentials. Saturation never queues an unbounded request.
pub struct Pool(Vec<Mutex<Client>>);

impl Pool {
    pub fn new(mut clients: Vec<Client>) -> Result<Self> {
        if !(1..=32).contains(&clients.len()) {
            return Err(Code::InvalidArgument);
        }
        for client in &mut clients {
            client
                .batch_execute(
                    "SET search_path = pg_catalog; SET row_security = on;
                SET lock_timeout = '2s'; SET statement_timeout = '5s';",
                )
                .map_err(database)?;
            crate::migration::check(client)?;
            let ok: bool = client
                .query_one(include_str!("role.sql"), &[])
                .map_err(database)?
                .try_get(0)
                .map_err(database)?;
            if !ok {
                return Err(Code::Forbidden);
            }
        }
        Ok(Self(clients.into_iter().map(Mutex::new).collect()))
    }

    /// The repository borrows this transaction and cannot escape its scope.
    /// Commit errors are never retried here. Keep external effects outside.
    pub fn transaction<T>(
        &self,
        scope: Scope,
        f: impl FnOnce(&mut Repository<'_>) -> Result<T>,
    ) -> Result<T> {
        let mut unavailable = false;
        for slot in &self.0 {
            let mut client = match slot.try_lock() {
                Ok(c) if !c.is_closed() => c,
                Err(TryLockError::WouldBlock) => continue,
                _ => {
                    unavailable = true;
                    continue;
                }
            };
            // After a concurrent INSERT wins an idempotency key, the next
            // statement must see its committed operation.
            let mut tx = client
                .build_transaction()
                .isolation_level(postgres::IsolationLevel::ReadCommitted)
                .start()
                .map_err(database)?;
            tx.batch_execute(LIMITS).map_err(database)?;
            let tenant = uuid(scope.org)?;
            let project = uuid(scope.project)?;
            tx.query_one(
                "SELECT set_config('orion.tenant_id',$1,true),
                                 set_config('orion.project_id',$2,true)",
                &[&tenant.to_string(), &project.to_string()],
            )
            .map_err(database)?;
            let mut repo = Repository::new(tx, tenant, project);
            let result = f(&mut repo);
            match repo.failure.map_or(result, Err) {
                Ok(value) => {
                    // COMMIT on an aborted PostgreSQL transaction can report
                    // ROLLBACK as success if a caller caught the query error.
                    repo.tx.simple_query("SELECT 1").map_err(database)?;
                    repo.tx.commit().map_err(commit)?;
                    return Ok(value);
                }
                Err(code) => {
                    repo.tx.rollback().map_err(database)?;
                    return Err(code);
                }
            }
        }
        Err(if unavailable {
            Code::Unavailable
        } else {
            Code::ResourceExhausted
        })
    }
}
