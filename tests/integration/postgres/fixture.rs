//! Shared private-cluster setup for store and reconciliation tests.
use orion_domain::*;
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

pub struct Fixture {
    pub scope: Scope,
    pub name: String,
}
impl Fixture {
    pub fn new() -> Self {
        Self::at(LATEST)
    }
    pub fn at(version: usize) -> Self {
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
        if version >= 6 {
            db.grant_pages();
        }
        db
    }

    #[allow(dead_code)] // Shared with non-catalog fixtures.
    pub fn grant_catalog(&self) {
        self.owner().batch_execute(&format!("
            CREATE ROLE {0}_publisher NOLOGIN IN ROLE {0};
            GRANT SELECT, INSERT (tenant_id,project_id,revision,image_id,snapshot,name,sequence,envelope,envelope_hash),
                UPDATE (state,published_once,resource_version)
                ON orion.template_revisions TO {0}_publisher;
            GRANT SELECT, INSERT ON orion.template_requests TO {0}_publisher;
            CREATE ROLE {0}_retention NOLOGIN;
            GRANT USAGE ON SCHEMA orion TO {0}_retention;
            GRANT SELECT ON orion.schema_migrations TO {0}_retention;
            GRANT SELECT, UPDATE (envelope,resource_version)
                ON orion.template_revisions TO {0}_retention;
            GRANT SELECT, INSERT (tenant_id,project_id,revision,holder), UPDATE (released)
                ON orion.template_pins TO {0}_retention;", self.name)).unwrap();
    }
    #[allow(dead_code)]
    pub fn publisher(&self) -> Client {
        let mut c = self.owner();
        c.batch_execute(&format!("SET ROLE {}_publisher", self.name))
            .unwrap();
        c
    }
    #[allow(dead_code)]
    pub fn retention(&self) -> Client {
        let mut c = self.owner();
        c.batch_execute(&format!("SET ROLE {}_retention", self.name))
            .unwrap();
        c
    }
    pub fn grant_pages(&self) {
        self.owner()
            .batch_execute(&format!(
                "GRANT SELECT,
                INSERT (tenant_id,project_id,slot,actor,page_size,model_digest,last_position,
                        end_position,initial_snapshot,own_xid,expires_at),
                UPDATE (token,actor,page_size,model_digest,last_position,
                        end_position,initial_snapshot,own_xid,expires_at)
                ON orion.sandbox_pages TO {}",
                self.name
            ))
            .unwrap();
    }

    pub fn grant_scheduler(&self) {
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
        let version: i32 = self
            .owner()
            .query_one("SELECT max(version) FROM orion.schema_migrations", &[])
            .unwrap()
            .get(0);
        if version >= 5 {
            self.grant_receipts();
        }
        if version >= 7 {
            self.grant_checkpoints();
        }
    }
    pub fn grant_checkpoints(&self) {
        self.owner()
            .batch_execute(&format!(
                "GRANT INSERT(stored), UPDATE(retained_disk,checkpoint)
                ON orion.sandbox_leases TO {}_scheduler",
                self.name
            ))
            .unwrap();
    }
    pub fn grant_receipts(&self) {
        self.owner()
            .batch_execute(&format!(
                "GRANT UPDATE(pending_challenge,pending_until,renewal_due)
            ON orion.sandbox_leases TO {}_scheduler",
                self.name
            ))
            .unwrap();
    }
    pub fn scheduling(&self) -> Client {
        let mut c = self.owner();
        c.batch_execute(&format!("SET ROLE {}_scheduler", self.name))
            .unwrap();
        c
    }
    pub fn scheduler(&self, n: usize) -> Pool {
        Pool::scheduler((0..n).map(|_| self.scheduling()).collect()).unwrap()
    }

    pub fn grant_events(&self) {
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
    pub fn provision(&self, scope: Scope) {
        provision(&mut self.owner(), scope).unwrap()
    }
    pub fn owner(&self) -> Client {
        connect(&self.name)
    }
    pub fn limited(&self) -> Client {
        let mut client = self.owner();
        client
            .batch_execute(&format!("SET ROLE {}", self.name))
            .unwrap();
        client
    }
    pub fn pool(&self, n: usize) -> Pool {
        Pool::new((0..n).map(|_| self.limited()).collect()).unwrap()
    }
}
