//! Runs only via the private socket created by tools/postgres.py.
mod delivery;
#[path = "../../contract/idempotency/postgres.rs"]
mod idempotency;
mod lifecycle;
mod placement;
mod placement_security;
#[path = "../../chaos/control-restart/replay.rs"]
mod replay;
mod reservation;
mod upgrade;
use orion_domain::*;
use orion_errors::Code;
use orion_store::{LATEST, Pool, migrate, provision};
use postgres::{Client, Config, NoTls};
use std::{env, path::PathBuf};
use uuid::Uuid;

fn connect(name: &str) -> Client {
    let socket =
        PathBuf::from(env::var_os("ORION_TEST_PG_SOCKET").expect("run just test-postgres"));
    assert!(
        socket.parent() == Some(std::path::Path::new("/tmp"))
            && socket
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("orion-pg-")
    );
    let mut c = Config::new()
        .host_path(&socket)
        .user(&env::var("ORION_TEST_PG_USER").unwrap())
        .dbname(name)
        .connect(NoTls)
        .unwrap();
    let data: String = c.query_one("SHOW data_directory", &[]).unwrap().get(0);
    assert_eq!(
        PathBuf::from(data).canonicalize().unwrap(),
        socket.join("data").canonicalize().unwrap()
    );
    c
}

struct Fixture {
    scope: Scope,
    name: String,
}
impl Fixture {
    fn new() -> Self {
        Self::at(LATEST)
    }
    fn at(version: usize) -> Self {
        let name = format!("test_{}", Uuid::new_v4().simple());
        let scope = Scope {
            org: OrganizationId::generate(),
            project: ProjectId::generate(),
        };
        connect("postgres")
            .batch_execute(&format!("CREATE DATABASE {name}"))
            .unwrap();
        let db = Self { scope, name };
        let mut c = db.owner();
        migrate(&mut c, version).unwrap();
        db.provision(scope);
        let role = &db.name;
        c.batch_execute(&format!("CREATE ROLE {role} NOLOGIN;
            GRANT USAGE ON SCHEMA orion TO {role};
            GRANT SELECT ON orion.schema_migrations TO {role};
            GRANT SELECT, INSERT (tenant_id,project_id,id,spec,status,desired_state,phase,
                generation,observed_generation,resource_version,fencing_token,runtime_profile,
                template_digest,created_at,updated_at),
                UPDATE (status,desired_state,phase,generation,observed_generation,resource_version,updated_at,deleted_at)
                ON orion.sandboxes TO {role};
            GRANT SELECT, INSERT, UPDATE (state,error_code,updated_at)
                ON orion.sandbox_operations TO {role};")).unwrap();
        if version >= 3 {
            db.grant_events();
        }
        if version >= 4 {
            db.grant_scheduler();
        }
        db
    }

    fn grant_scheduler(&self) {
        self.owner().batch_execute(&format!("
            CREATE ROLE {0}_scheduler NOLOGIN IN ROLE {0};
            GRANT UPDATE (fencing_token,assigned_node_id,assigned_region,runtime_backend,assignment_generation)
                ON orion.sandboxes TO {0}_scheduler;
            GRANT UPDATE (fencing_token) ON orion.sandbox_operations TO {0}_scheduler;
            GRANT SELECT, UPDATE (used_cpu,used_memory,used_disk,used_slots)
                ON orion.placement_nodes TO {0}_scheduler;
            GRANT SELECT, INSERT (tenant_id,project_id,id,sandbox_id,operation_id,node_id,
                generation,fencing_token,cpu_millis,memory_mib,disk_mib,expires_at),
                UPDATE (expires_at,released_at) ON orion.sandbox_leases TO {0}_scheduler;",
            self.name)).unwrap();
    }
    fn scheduling(&self) -> Client {
        let mut c = self.owner();
        c.batch_execute(&format!("SET ROLE {}_scheduler", self.name))
            .unwrap();
        c
    }
    fn scheduler(&self, n: usize) -> Pool {
        Pool::scheduler((0..n).map(|_| self.scheduling()).collect()).unwrap()
    }

    fn grant_events(&self) {
        self.owner()
            .batch_execute(&format!(
                "
            GRANT SELECT, INSERT ON orion.idempotency_keys TO {0};
            GRANT SELECT, INSERT (tenant_id,project_id,operation_id,sequence,reason,state,error_code)
                ON orion.operation_events TO {0};
            GRANT SELECT, INSERT (tenant_id,project_id,event_id,topic,operation_id,version,superseded)
                ON orion.inbox TO {0};
            GRANT SELECT, INSERT (tenant_id,project_id,id,operation_id,version,topic),
                UPDATE (token,lease_until,delivered_at) ON orion.outbox TO {0};",
                self.name
            ))
            .unwrap();
    }
    fn provision(&self, scope: Scope) {
        provision(&mut self.owner(), scope).unwrap()
    }
    fn owner(&self) -> Client {
        connect(&self.name)
    }
    fn limited(&self) -> Client {
        let mut client = self.owner();
        client
            .batch_execute(&format!("SET ROLE {}", self.name))
            .unwrap();
        client
    }
    fn pool(&self, n: usize) -> Pool {
        Pool::new((0..n).map(|_| self.limited()).collect()).unwrap()
    }
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn upgrade_preserves_prior_rows_and_prior_queries() {
    let db = Fixture::at(1);
    let mut owner = db.owner();
    assert_eq!(
        Pool::new(vec![db.limited()]).err(),
        Some(Code::PreconditionFailed)
    );
    let prior = "INSERT INTO orion.sandboxes
        (tenant_id,project_id,id,spec,status,desired_state,phase,generation,observed_generation,
         resource_version,fencing_token,runtime_profile,template_digest,created_at,updated_at)
        SELECT tenant_id,id,$1,$2,$3,1,1,1,0,1,7,2,$4,'epoch','epoch' FROM orion.projects";
    let spec = SandboxSpec::new(
        RuntimeProfile::Flash,
        "flash.v2".into(),
        Limits::new(250, 128).unwrap(),
        vec![],
        Labels::new(),
    )
    .unwrap();
    let seed = |c: &mut Client| {
        let raw = Uuid::now_v7();
        let id = format!("sbx_{raw}").parse().unwrap();
        let status = orion_state_machine::Lifecycle::new(id, 0).status;
        c.execute(
            prior,
            &[
                &raw,
                &serde_json::json!(spec),
                &serde_json::json!(status),
                &vec![3_u8; 32],
            ],
        )
        .unwrap();
        id
    };
    let id = seed(&mut owner);
    migrate(&mut owner, LATEST).unwrap();
    migrate(&mut owner, LATEST).unwrap();
    db.grant_events();
    let second = seed(&mut owner);
    let pool = db.pool(1);
    for key in [id, second] {
        let row = pool.transaction(db.scope, |r| r.get(key)).unwrap();
        assert_eq!(row.spec, spec);
        assert_eq!(row.lifecycle.fence, Fence::new(7).unwrap());
        assert_eq!(row.template_digest, [3; 32]);
    }
    assert_eq!(
        owner
            .query("SELECT id, spec, status FROM orion.sandboxes", &[])
            .unwrap()
            .len(),
        2
    );
    assert_eq!(migrate(&mut owner, 1), Err(Code::PreconditionFailed));
    owner
        .batch_execute(
            "UPDATE orion.schema_migrations SET digest=repeat('a',32)::bytea WHERE version=1",
        )
        .unwrap();
    assert_eq!(migrate(&mut owner, LATEST), Err(Code::PreconditionFailed));
    assert_eq!(
        Pool::new(vec![db.limited()]).err(),
        Some(Code::PreconditionFailed)
    );
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn failed_expansion_is_atomic_and_newer_schema_is_refused() {
    let db = Fixture::at(1);
    let mut c = db.owner();
    c.batch_execute("CREATE TABLE orion.assigned_sandboxes (id uuid)")
        .unwrap();
    assert!(migrate(&mut c, LATEST).is_err());
    assert_eq!(
        c.query("SELECT version FROM orion.schema_migrations", &[])
            .unwrap()
            .len(),
        1
    );
    assert!(c.query("SELECT 1 FROM information_schema.columns WHERE table_schema='orion' AND table_name='sandboxes' AND column_name='name'",&[]).unwrap().is_empty());
    c.batch_execute(
        "INSERT INTO orion.schema_migrations(version,digest) VALUES(99,repeat('a',32)::bytea)",
    )
    .unwrap();
    assert_eq!(migrate(&mut c, LATEST), Err(Code::PreconditionFailed));
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn limited_role_and_pool_fail_closed() {
    let db = Fixture::new();
    assert_eq!(Pool::new(vec![]).err(), Some(Code::InvalidArgument));
    assert_eq!(Pool::new(vec![db.owner()]).err(), Some(Code::Forbidden));
    db.provision(db.scope);
    let bad = Scope {
        org: OrganizationId::generate(),
        ..db.scope
    };
    assert_eq!(provision(&mut db.owner(), bad), Err(Code::Conflict));
    let pool = db.pool(1);
    let op = pool
        .transaction(db.scope, |r| {
            assert_eq!(
                pool.transaction(db.scope, |_| Ok(())),
                Err(Code::ResourceExhausted)
            );
            r.create(&lifecycle::spec(), [1; 32], 1_800_000_000_003)
        })
        .unwrap();
    let mut c = db.limited();
    for table in ["sandboxes", "sandbox_operations"] {
        assert!(
            c.query(&format!("SELECT * FROM orion.{table}"), &[])
                .unwrap()
                .is_empty()
        );
    }
    assert!(c.query("SELECT * FROM orion.projects", &[]).is_err());
    assert!(
        c.batch_execute("UPDATE orion.sandboxes SET fencing_token=1")
            .is_err()
    );
    assert_eq!(
        pool.transaction(db.scope, |r| r.get(op.resource_id))
            .unwrap()
            .lifecycle
            .metadata
            .created_at,
        op.created_at
    );
    db.owner()
        .batch_execute("UPDATE orion.sandboxes SET runtime_profile=3")
        .unwrap();
    assert_eq!(
        pool.transaction(db.scope, |r| r.get(op.resource_id)),
        Err(Code::Internal)
    );
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn sql_error_cannot_produce_a_false_success() {
    let db = Fixture::new();
    let pool = db.pool(1);
    db.owner()
        .batch_execute("ALTER TABLE orion.sandbox_operations ADD CHECK (state<>1)")
        .unwrap();
    assert!(
        pool.transaction(db.scope, |r| {
            assert_eq!(
                r.create(&lifecycle::spec(), [2; 32], 1),
                Err(Code::InvalidArgument)
            );
            Ok(())
        })
        .is_err()
    );
    assert!(
        db.owner()
            .query("SELECT id FROM orion.sandboxes", &[])
            .unwrap()
            .is_empty()
    );
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn excessive_grants_are_refused_before_use() {
    let db = Fixture::new();
    for grant in [
        "TRUNCATE ON orion.sandboxes",
        "UPDATE (fencing_token) ON orion.sandboxes",
        "SELECT ON orion.projects",
        "DELETE ON orion.sandbox_operations",
    ] {
        db.owner()
            .batch_execute(&format!("GRANT {grant} TO {}", db.name))
            .unwrap();
        assert_eq!(
            Pool::new(vec![db.limited()]).err(),
            Some(Code::Forbidden),
            "{grant}"
        );
        db.owner()
            .batch_execute(&format!("REVOKE {grant} FROM {}", db.name))
            .unwrap();
    }
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn server_disconnect_rolls_back_without_redispatch() {
    let db = Fixture::new();
    let mut client = db.limited();
    let pid: i32 = client
        .query_one("SELECT pg_backend_pid()", &[])
        .unwrap()
        .get(0);
    let pool = Pool::new(vec![client]).unwrap();
    let mut pending = None;
    let result = pool.transaction(db.scope, |r| {
        pending = Some(r.create(&lifecycle::spec(), [3; 32], 1)?);
        let stopped: bool = db
            .owner()
            .query_one("SELECT pg_terminate_backend($1,2000)", &[&pid])
            .unwrap()
            .get(0);
        assert!(stopped);
        Ok(())
    });
    assert!(
        matches!(result, Err(Code::Unavailable | Code::OutcomeUnknown)),
        "{result:?}"
    );
    let op = pending.unwrap();
    let replacement = db.pool(1);
    assert_eq!(
        replacement.transaction(db.scope, |r| r.operation(op.id)),
        Err(Code::NotFound)
    );
    assert_eq!(
        replacement.transaction(db.scope, |r| r.get(op.resource_id)),
        Err(Code::NotFound)
    );
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn row_security_filters_even_without_repository_predicates() {
    let db = Fixture::new();
    let s = db.scope;
    let other = Scope {
        project: ProjectId::generate(),
        ..s
    };
    db.provision(other);
    let pool = db.pool(1);
    for scope in [s, other] {
        pool.transaction(scope, |r| r.create(&lifecycle::spec(), [1; 32], 1))
            .unwrap();
    }
    let mut c = db.limited();
    let mut tx = c.transaction().unwrap();
    let tenant = s.org.to_string()[4..].to_owned();
    let project = s.project.to_string()[4..].to_owned();
    tx.query_one(
        "SELECT set_config('orion.tenant_id',$1,true),set_config('orion.project_id',$2,true)",
        &[&tenant, &project],
    )
    .unwrap();
    for table in ["sandboxes", "sandbox_operations"] {
        let rows = tx
            .query(&format!("SELECT project_id::text FROM orion.{table}"), &[])
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].get::<_, String>(0), project);
    }
    let err=tx.execute("INSERT INTO orion.sandboxes
        (tenant_id,project_id,id,spec,status,desired_state,phase,generation,observed_generation,
         resource_version,fencing_token,runtime_profile,template_digest,created_at,updated_at)
        SELECT tenant_id,$1,$2,spec,status,desired_state,phase,generation,observed_generation,
         resource_version,fencing_token,runtime_profile,template_digest,created_at,updated_at FROM orion.sandboxes",
        &[&Uuid::parse_str(&other.project.to_string()[4..]).unwrap(),&Uuid::now_v7()]).unwrap_err();
    assert_eq!(
        err.code(),
        Some(&postgres::error::SqlState::INSUFFICIENT_PRIVILEGE)
    );
    tx.rollback().unwrap();
    assert!(
        c.query("SELECT * FROM orion.sandboxes", &[])
            .unwrap()
            .is_empty()
    );
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn concurrent_migrations_apply_each_step_once() {
    let db = Fixture::at(1);
    let mut a = db.owner();
    let mut b = db.owner();
    let (left, right) = std::thread::scope(|s| {
        let one = s.spawn(|| migrate(&mut a, LATEST));
        let two = migrate(&mut b, LATEST);
        (one.join().unwrap(), two)
    });
    assert_eq!((left, right), (Ok(()), Ok(())));
    assert_eq!(
        a.query("SELECT version FROM orion.schema_migrations", &[])
            .unwrap()
            .len(),
        LATEST
    );
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn failed_second_write_cannot_commit_a_superseded_operation() {
    let db = Fixture::new();
    let pool = db.pool(1);
    let op = pool
        .transaction(db.scope, |r| r.create(&lifecycle::spec(), [3; 32], 1))
        .unwrap();
    db.owner()
        .batch_execute("ALTER TABLE orion.sandbox_operations ADD CHECK(kind<>4)")
        .unwrap();
    let result = pool.transaction(db.scope, |r| {
        assert_eq!(
            r.request(op.resource_id, Kind::Delete, ResourceVersion::FIRST, 2),
            Err(Code::InvalidArgument)
        );
        Ok(())
    });
    assert_eq!(result, Err(Code::InvalidArgument));
    assert_eq!(
        pool.transaction(db.scope, |r| r.operation(op.id)).unwrap(),
        op
    );
    let sb = pool
        .transaction(db.scope, |r| r.get(op.resource_id))
        .unwrap();
    assert_eq!(sb.lifecycle.metadata.generation, Generation::FIRST);
    assert_eq!(sb.lifecycle.desired_state, Desired::Running);
}
