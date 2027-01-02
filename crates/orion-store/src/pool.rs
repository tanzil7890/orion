use crate::{LIMITS, Repository, commit, database, models::uuid};
use orion_domain::Scope;
use orion_errors::{Code, Result};
use postgres::Client;
use std::sync::{Mutex, TryLockError};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Application,
    Scheduler,
    #[cfg(feature = "dev-model")]
    Publisher,
    #[cfg(feature = "dev-model")]
    Retention,
}

/// A small, fixed set of dedicated blocking connections. The caller selects
/// transport and credentials. Saturation never queues an unbounded request.
pub struct Pool {
    slots: Vec<Mutex<Client>>,
    scheduler: bool,
}

impl Pool {
    pub fn new(clients: Vec<Client>) -> Result<Self> {
        Self::open(clients, Role::Application)
    }

    /// Dedicated scheduler sessions. Never grant these privileges to API workers.
    pub fn scheduler(clients: Vec<Client>) -> Result<Self> {
        Self::open(clients, Role::Scheduler)
    }

    /// The private catalog login can publish but cannot release pins or
    /// collect an envelope. A separate login handles retention.
    #[cfg(feature = "dev-model")]
    pub fn publisher(clients: Vec<Client>) -> Result<Self> {
        Self::open(clients, Role::Publisher)
    }
    #[cfg(feature = "dev-model")]
    pub fn retention(clients: Vec<Client>) -> Result<Self> {
        Self::open(clients, Role::Retention)
    }

    fn open(mut clients: Vec<Client>, role: Role) -> Result<Self> {
        let scheduler = role == Role::Scheduler;
        #[cfg(feature = "dev-model")]
        let (publisher, retention) = (role == Role::Publisher, role == Role::Retention);
        #[cfg(not(feature = "dev-model"))]
        let (publisher, retention) = (false, false);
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
                .query_one(
                    include_str!("role.sql"),
                    &[&scheduler, &publisher, &retention],
                )
                .map_err(database)?
                .try_get(0)
                .map_err(database)?;
            if !ok {
                return Err(Code::Forbidden);
            }
        }
        Ok(Self {
            slots: clients.into_iter().map(Mutex::new).collect(),
            scheduler,
        })
    }

    /// The repository borrows this transaction and cannot escape its scope.
    /// Commit errors are never retried here. Keep external effects outside.
    pub fn transaction<T>(
        &self,
        scope: Scope,
        f: impl FnOnce(&mut Repository<'_>) -> Result<T>,
    ) -> Result<T> {
        let mut unavailable = false;
        for slot in &self.slots {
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
            let mut repo = Repository::new(tx, tenant, project, self.scheduler);
            let result = f(&mut repo);
            match repo.failure.map_or(result, Err) {
                Ok(value) => {
                    // COMMIT on an aborted PostgreSQL transaction can report
                    // ROLLBACK as success if a caller caught the query error.
                    repo.tx.simple_query("SELECT 1").map_err(database)?;
                    repo.check_deadlines()?;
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
