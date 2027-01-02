//! Linux-only qualification of the real signed bundle on a disposable
//! runner. Keep all database credentials out of the node admission probe.
#[allow(dead_code)]
mod fixture;

use orion_control::catalog::CatalogKey;
use orion_domain::{RequestId, Scope};
use orion_errors::Code;
use orion_store::catalog::State;
use std::{env, fs, path::Path, process::Command};

#[test]
#[ignore = "requires isolated Linux KVM and PostgreSQL"]
fn live_signed_template_activation() {
    assert_eq!(env::consts::OS, "linux");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    assert_eq!(
        env::var("RUNNER_ENVIRONMENT").as_deref(),
        Ok("github-hosted")
    );
    assert_eq!(
        env::var("GITHUB_REPOSITORY").as_deref(),
        Ok("tanzil7890/orion")
    );
    let public = fs::read_to_string(root.join("target/flash/public.hex")).unwrap();
    let bytes = fs::read(root.join("target/flash/template.json")).unwrap();
    let scope = Scope {
        org: "org_018f7465-04d4-7000-8000-000000000002".parse().unwrap(),
        project: "prj_018f7465-04d4-7000-8000-000000000001".parse().unwrap(),
    };
    let key = CatalogKey::parse(&public).unwrap();
    let verify = |bytes: &[u8]| key.verify(scope, bytes);
    let (_, metadata) = verify(&bytes).unwrap();
    let revision = metadata.revision;

    let db = fixture::Fixture::new();
    db.provision(scope);
    db.grant_catalog();
    db.owner()
        .batch_execute(&format!(
            "CREATE ROLE orion_http LOGIN IN ROLE {}_publisher",
            db.name
        ))
        .unwrap();
    let run = |phase: &str| {
        let status = Command::new("python3")
            .args(["tests/contract/catalog_http.py", phase])
            .current_dir(&root)
            .env("ORION_TEST_CONTROL", env!("CARGO_BIN_EXE_orion-control"))
            .env("ORION_TEST_DB", &db.name)
            .env("ORION_TEST_PROJECT", scope.project.to_string())
            .env("ORION_TEST_ORG", scope.org.to_string())
            .env("ORION_TEST_CATALOG_PUBLIC", &public)
            .env("ORION_TEST_CATALOG_ENVELOPE", hex::encode(&bytes))
            .status()
            .unwrap();
        assert!(status.success());
    };
    run("publish");
    let pins = orion_store::Pool::retention(vec![db.retention()]).unwrap();
    let holder = RequestId::generate();
    let acquire = || pins.transaction(scope, |r| r.pin_template(revision, holder, verify));
    assert_eq!(acquire().unwrap(), bytes);
    println!("PASS authenticated catalog publication and committed activation pin");
    let probe = Command::new("/bin/bash")
        .current_dir(&root)
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .env("RUNNER_ENVIRONMENT", "github-hosted")
        .arg("tests/integration/image-build/admit.sh")
        .arg(revision.to_string())
        .arg(&public)
        .status()
        .unwrap();
    assert!(probe.success());

    run("revoke");
    assert_eq!(acquire(), Err(Code::Forbidden));
    assert_eq!(
        pins.transaction(scope, |r| r.pin_template(
            revision,
            RequestId::generate(),
            verify
        )),
        Err(Code::Forbidden)
    );
    pins.transaction(scope, |r| {
        assert_eq!(r.collect_templates()?, 0);
        assert!(r.catalog_record(revision)?.retained);
        r.release_template(revision, holder)?;
        assert_eq!(r.collect_templates()?, 1);
        let tombstone = r.catalog_record(revision)?;
        assert_eq!(tombstone.state, State::Revoked);
        assert!(!tombstone.retained);
        Ok(())
    })
    .unwrap();
    println!("PASS revoked revision denied new admission and retained pinned bytes until release");
}
