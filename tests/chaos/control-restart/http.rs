//! The service gets a peer-authenticated login with only application grants.
//! Provision databases through the existing private test harness.
#![cfg(unix)]
#[path = "../../integration/postgres/fixture.rs"]
#[allow(dead_code)]
mod fixture;
use fixture::Fixture;
use orion_application::{Mutation, Principal};
use orion_domain::*;
use orion_errors::Code;
use orion_store::Reason;
use std::{env, path::Path, process::Command};

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn authenticated_http_contract_and_crash_recovery() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let script = "tests/contract/postgres_http_test.py";
    let cases = Command::new("python3")
        .args([script, "--cases"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(
        cases.status.success(),
        "{}",
        String::from_utf8_lossy(&cases.stderr)
    );
    let cases = String::from_utf8(cases.stdout).unwrap();
    assert!(cases.lines().count() >= 7);
    let mut first = true;
    for case in cases.lines() {
        let db = Fixture::new();
        let mut admin = db.owner();
        if first {
            admin.batch_execute("CREATE ROLE orion_http LOGIN").unwrap();
            first = false;
        }
        admin
            .batch_execute(&format!("GRANT {} TO orion_http", db.name))
            .unwrap();
        let result = Command::new("python3")
            .args([script, case])
            .current_dir(&root)
            .env("ORION_TEST_CONTROL", env!("CARGO_BIN_EXE_orion-control"))
            .env("ORION_TEST_DB", &db.name)
            .env("ORION_TEST_PROJECT", db.scope.project.to_string())
            .env("ORION_TEST_ORG", db.scope.org.to_string())
            .status()
            .unwrap();
        admin
            .batch_execute(&format!("REVOKE {} FROM orion_http", db.name))
            .unwrap();
        assert!(result.success(), "{case}");
    }
}

fn create() -> Mutation {
    Mutation::Create(
        SandboxSpec::new(
            RuntimeProfile::Auto,
            "dev.v1".into(),
            Limits::new(250, 128).unwrap(),
            vec![Capability::Script],
            Labels::new(),
        )
        .unwrap(),
    )
}

#[test]
#[ignore = "requires private PostgreSQL 16 cluster"]
fn model_cannot_observe_or_reconcile_other_domains() {
    let f = Fixture::new();
    let p = Principal {
        scope: f.scope,
        identity: 1,
    };
    let pool = f.pool(1);
    let run = |key: &str| pool.transaction(p.scope, |r| r.submit_model(p, key, &create(), 10));
    let op = run("model-api-request-01").unwrap();
    let other = pool
        .transaction(p.scope, |r| {
            r.submit(p, "different-digest", &create(), Some([7; 32]), 11)
        })
        .unwrap();
    let target = other.resource_id;
    let change = Mutation::Change {
        target,
        kind: Kind::Delete,
        version: ResourceVersion::FIRST,
    };
    assert_eq!(run("different-digest"), Err(Code::NotFound));
    assert_eq!(
        pool.transaction(p.scope, |r| r.submit_model(
            p,
            "delete-request-1",
            &change,
            11
        )),
        Err(Code::NotFound)
    );
    assert_eq!(
        pool.transaction(p.scope, |r| r.model_operation(other.id)),
        Err(Code::NotFound)
    );
    let page = pool
        .transaction(p.scope, |r| {
            r.list_model(p, 10, None, orion_store::model::digest())
        })
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].lifecycle.metadata.id, op.resource_id);
    let faked = pool.transaction(p.scope, |r| r.list_model(p, 10, None, [7; 32]));
    assert!(faked.is_err());
    for (step, phase) in [Phase::Placing, Phase::Starting, Phase::Ready]
        .into_iter()
        .enumerate()
    {
        let pool = f.pool(1);
        assert!(
            pool.transaction(p.scope, |r| r.model_step(12 + step as u64))
                .unwrap()
        );
        let sb = pool
            .transaction(p.scope, |r| r.model_get(op.resource_id))
            .unwrap();
        assert_eq!(sb.lifecycle.status.phase, phase);
    }
    assert!(!pool.transaction(p.scope, |r| r.model_step(16)).unwrap());
    assert_eq!(
        pool.transaction(p.scope, |r| r.operation(other.id))
            .unwrap(),
        other
    );
    let events = pool
        .transaction(p.scope, |r| r.history(op.id, 0, 16))
        .unwrap();
    assert_eq!(
        events.iter().map(|e| e.reason).collect::<Vec<_>>(),
        [Reason::Pending, Reason::Dispatch, Reason::Success]
    );
}
