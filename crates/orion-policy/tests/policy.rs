#![cfg(target_os = "linux")]
use orion_domain::*;
use orion_errors::Code;
use orion_policy::*;
use orion_protocol::{
    Lease,
    flash::{Action, Command},
};
use serde_json::{Value, json};
fn config() -> Value {
    json!({"version":1,"revision":5,"project":ProjectId::generate(),
 "grants":["read","tool"],"host":"","addresses":[],"port":443,"tool_digest":tool_digest()})
}
fn encode(p: &Value) -> Vec<u8> {
    serde_json::to_vec(p).unwrap()
}
#[test]
fn strict_and_canonical() {
    let mut p = config();
    let digest = Policy::compile(&encode(&p)).unwrap().digest().unwrap();
    p["grants"] = json!(["tool", "read"]);
    assert_eq!(
        Policy::compile(&encode(&p)).unwrap().digest().unwrap(),
        digest
    );
    for (k, v) in [
        ("version", json!(2)),
        ("unrestricted", json!(true)),
        ("grants", json!(["read", "read"])),
        ("grants", json!(["raw"])),
        ("tool_digest", json!("unregistered")),
    ] {
        let mut bad = p.clone();
        bad[k] = v;
        assert!(Policy::compile(&encode(&bad)).is_err());
    }
}
#[test]
fn bind_scope_request_and_expiry() {
    let issuer = Issuer::new(&encode(&config()), &[17; 32]).unwrap();
    let bundle = issuer.bundle().unwrap();
    let pk = issuer.public();
    assert!(Verified::load(&bundle, pk, 6).is_err());
    assert!(Verified::load(&bundle, &[0; 32], 5).is_err());
    let v = Verified::load(&bundle, pk, 5).unwrap();
    let lease = Lease {
        scope: Scope {
            org: OrganizationId::generate(),
            project: v.policy().project,
        },
        sandbox: SandboxId::generate(),
        generation: Generation::FIRST,
        fence: Fence::FIRST,
    };
    let mut c = Command {
        lease,
        assignment: None,
        expires: 2000,
        deadline: 500,
        sequence: 0,
        id: RequestId::generate(),
        proof: None,
        action: Action::Create,
    };
    assert_eq!(v.check(&c, 0), Err(Code::Forbidden));
    issuer.bind(&mut c, 0).unwrap();
    v.check(&c, 100).unwrap();
    assert_eq!(v.check(&c, 500), Err(Code::DeadlineExceeded));
    c.lease.scope.org = OrganizationId::generate();
    assert!(v.check(&c, 10).is_err());
    c.assignment = Some([1; 32]);
    c.action = Action::Renew { until: 10_000 };
    issuer.bind(&mut c, 10).unwrap();
    v.check(&c, 11).unwrap();
    c.assignment = Some([2; 32]);
    assert_eq!(v.check(&c, 11), Err(Code::Forbidden));
    c.assignment = Some([1; 32]);
    c.expires -= 1;
    assert_eq!(v.check(&c, 11), Err(Code::Forbidden));
    c.expires += 1;
    c.action = Action::Renew { until: 10_001 };
    assert_eq!(v.check(&c, 11), Err(Code::Forbidden));
    c.action = Action::Terminate;
    assert_eq!(v.check(&c, 11), Err(Code::Forbidden));
    for action in [
        Action::CreateStored,
        Action::HibernateStored,
        Action::ResumeStored {
            checkpoint: [1; 32],
        },
    ] {
        c.action = action;
        assert_eq!(issuer.bind(&mut c, 10), Err(Code::Forbidden));
    }
    let mut policy = config();
    policy["project"] = json!(c.lease.scope.project);
    policy["grants"] = json!(["checkpoint"]);
    let stored = Issuer::new(&encode(&policy), &[42; 32]).unwrap();
    let verifier = Verified::load(&stored.bundle().unwrap(), stored.public(), 5).unwrap();
    stored.bind(&mut c, 10).unwrap();
    verifier.check(&c, 11).unwrap();
    c.action = Action::ResumeStored {
        checkpoint: [2; 32],
    };
    assert_eq!(verifier.check(&c, 11), Err(Code::Forbidden));
    c.action = Action::CreateStored;
    assert_eq!(verifier.check(&c, 11), Err(Code::Forbidden));
    c.assignment = None;
    c.lease.scope.project = ProjectId::generate();
    assert!(issuer.bind(&mut c, 10).is_err());
    c.lease = lease;
    c.action = Action::Hibernate;
    assert!(issuer.bind(&mut c, 10).is_err());
    c.action = Action::Capability {
        grant: Grant::Read,
        input: "a".into(),
        limit: 2,
    };
    issuer.bind(&mut c, 10).unwrap();
    v.check(&c, 10).unwrap();
    c.action = Action::Capability {
        grant: Grant::Read,
        input: "b".into(),
        limit: 2,
    };
    assert!(v.check(&c, 10).is_err());
}
